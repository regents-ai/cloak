import CCloakFFI
import Foundation
import Synchronization

public struct CloakFFIError: LocalizedError, Equatable, Sendable {
    public let code: String
    public let message: String

    public init(code: String, message: String) {
        self.code = code
        self.message = message
    }

    public var errorDescription: String? { message }
}

private struct EmptyParams: Encodable {}

private struct InvokeEnvelope<P: Encodable>: Encodable {
    let op: String
    let params: P
}

private struct ResponseEnvelope<R: Decodable>: Decodable {
    struct ErrBody: Decodable { let code: String; let message: String }
    let ok: Bool
    let result: R?
    let error: ErrBody?
}

private struct AnyCodableNull: Decodable {}

public enum CloakFFI {
    private static func makeEncoder() -> JSONEncoder {
        let e = JSONEncoder()
        e.dateEncodingStrategy = .iso8601
        return e
    }

    private static func makeDecoder() -> JSONDecoder {
        let d = JSONDecoder()
        d.dateDecodingStrategy = .custom { decoder in
            let s = try decoder.singleValueContainer().decode(String.self)
            let f1 = ISO8601DateFormatter()
            f1.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            if let dt = f1.date(from: s) { return dt }
            let f2 = ISO8601DateFormatter()
            f2.formatOptions = [.withInternetDateTime]
            if let dt = f2.date(from: s) { return dt }
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Invalid ISO8601 date: \(s)"))
        }
        return d
    }

    public static var abiVersion: String {
        takeString(cloak_ffi_version()) ?? "unknown"
    }

    public static func invoke<P: Encodable, R: Decodable>(_ op: String, params: P) throws -> R {
        let reqData = try makeEncoder().encode(InvokeEnvelope(op: op, params: params))
        guard let reqStr = String(data: reqData, encoding: .utf8) else {
            throw CloakFFIError(code: "encode", message: "Request JSON not UTF-8")
        }
        let raw = reqStr.withCString { takeString(cloak_ffi_invoke($0)) }
        return try decodeResponse(raw)
    }

    public static func invoke<R: Decodable>(_ op: String) throws -> R {
        try invoke(op, params: EmptyParams())
    }

    public static func invokeVoid<P: Encodable>(_ op: String, params: P) throws {
        let _: AnyCodableNull? = try invoke(op, params: params)
    }

    fileprivate static func takeString(_ ptr: UnsafeMutablePointer<CChar>?) -> String? {
        guard let ptr else { return nil }
        defer { cloak_ffi_free_string(ptr) }
        return String(cString: ptr)
    }

    fileprivate static func encodeJSON<T: Encodable>(_ value: T) throws -> String {
        let data = try makeEncoder().encode(value)
        guard let s = String(data: data, encoding: .utf8) else {
            throw CloakFFIError(code: "encode", message: "Params JSON not UTF-8")
        }
        return s
    }

    fileprivate static func decodeResponse<R: Decodable>(_ raw: String?) throws -> R {
        guard let raw, let data = raw.data(using: .utf8) else {
            throw CloakFFIError(code: "null_response", message: "cloak-ffi returned null response")
        }
        let env = try makeDecoder().decode(ResponseEnvelope<R>.self, from: data)
        if env.ok, let result = env.result {
            return result
        }
        if env.ok, R.self == AnyCodableNull?.self, let nilVal = (nil as AnyCodableNull?) as? R {
            return nilVal
        }
        if let err = env.error {
            throw CloakFFIError(code: err.code, message: err.message)
        }
        throw CloakFFIError(code: "decode", message: "Missing result in cloak-ffi response")
    }
}

/// RAII wrapper over an opaque stateful Rust engine handle in `cloak-ffi`.
public final class CloakFFIHandle: Sendable {
    private let id: Mutex<UInt64>

    public init<C: Encodable>(kind: String, config: C) throws {
        let cfgStr = try CloakFFI.encodeJSON(config)
        var errPtr: UnsafeMutablePointer<CChar>?
        let opened: UInt64 = kind.withCString { kPtr in
            cfgStr.withCString { cPtr in
                cloak_ffi_handle_open(kPtr, cPtr, &errPtr)
            }
        }
        if opened == 0 {
            let errRaw = CloakFFI.takeString(errPtr)
            let _: AnyCodableNull = try CloakFFI.decodeResponse(errRaw)
            throw CloakFFIError(code: "open_failed", message: "Failed to open \(kind)")
        }
        self.id = Mutex(opened)
    }

    public convenience init(kind: String) throws {
        try self.init(kind: kind, config: EmptyParams())
    }

    /// Wrap an already-opened handle ID returned from another handle op (e.g. `spawn_streaming_unscrubber`).
    public init(rawHandle: UInt64) {
        self.id = Mutex(rawHandle)
    }

    public func call<P: Encodable, R: Decodable>(_ op: String, params: P) throws -> R {
        let current = id.withLock { $0 }
        guard current != 0 else {
            throw CloakFFIError(code: "closed_handle", message: "Handle already closed")
        }
        let paramsStr = try CloakFFI.encodeJSON(params)
        let raw = op.withCString { oPtr in
            paramsStr.withCString { pPtr in
                CloakFFI.takeString(cloak_ffi_handle_invoke(current, oPtr, pPtr))
            }
        }
        return try CloakFFI.decodeResponse(raw)
    }

    public func call<R: Decodable>(_ op: String) throws -> R {
        try call(op, params: EmptyParams())
    }

    public func close() {
        let old = id.withLock { v -> UInt64 in
            let prev = v
            v = 0
            return prev
        }
        if old != 0 {
            _ = cloak_ffi_handle_close(old)
        }
    }

    deinit {
        close()
    }
}
