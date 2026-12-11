import Foundation
import LocalAuthentication

/// Reusable macOS device-owner re-authentication gate for sensitive wallet signing actions (P1-6).
///
/// Uses `LAContext` (`deviceOwnerAuthentication`: Touch ID / Watch / macOS account password)
/// with a short configurable grace window (default 60s) to protect user-initiated transfers,
/// bridges, and top-ups without breaking headless `XCTest` / Swift Testing runs.
public enum OwnerAuth {
    public enum Failure: Error, LocalizedError, Equatable, Sendable {
        case unavailable(String)
        case cancelled
        case failed(String)

        public var errorDescription: String? {
            switch self {
            case .unavailable(let detail): return detail
            case .cancelled: return "Authentication was cancelled."
            case .failed(let detail): return detail
            }
        }
    }

    public static let defaultGraceWindow: TimeInterval = 60

    private static let lock = NSLock()
    private nonisolated(unsafe) static var lastAuthenticatedAt: Date?

    /// Returns true ONLY when running inside automated XCTest / Swift Testing harnesses.
    public static var isRunningUnderUnitTests: Bool {
        let env = ProcessInfo.processInfo.environment
        if env["XCTestConfigurationFilePath"] != nil { return true }
        let proc = ProcessInfo.processInfo.processName
        return proc == "xctest" || proc == "swiftpm-testing-helper"
    }

    public static func invalidateGraceWindow() {
        lock.withLock { lastAuthenticatedAt = nil }
    }

    /// Prompts the device owner (Touch ID / macOS account password) before executing a
    /// user-initiated wallet signing operation. Reuses a recent successful authentication
    /// within `graceWindow` unless `bypassGrace` is true.
    public static func authenticateForSigning(
        reason: String,
        graceWindow: TimeInterval = defaultGraceWindow,
        bypassGrace: Bool = false
    ) async throws(Failure) {
        if isRunningUnderUnitTests { return }
        try await authenticateForSigning(
            reason: reason,
            graceWindow: graceWindow,
            bypassGrace: bypassGrace,
            now: { .now },
            evaluator: { prompt throws(Failure) in try await Self.evaluateDeviceOwner(reason: prompt) }
        )
    }

    /// Testable core accepting a clock and custom evaluator closure.
    public static func authenticateForSigning(
        reason: String,
        graceWindow: TimeInterval = defaultGraceWindow,
        bypassGrace: Bool = false,
        now: @Sendable () -> Date,
        evaluator: @Sendable (String) async throws(Failure) -> Void
    ) async throws(Failure) {
        let current = now()
        if !bypassGrace, graceWindow > 0 {
            let withinGrace = lock.withLock {
                if let last = lastAuthenticatedAt, current.timeIntervalSince(last) >= 0,
                   current.timeIntervalSince(last) < graceWindow {
                    return true
                }
                return false
            }
            if withinGrace { return }
        }
        try await evaluator(reason)
        lock.withLock { lastAuthenticatedAt = now() }
    }

    private static func evaluateDeviceOwner(reason: String) async throws(Failure) {
        let ctx = LAContext()
        var canErr: NSError?
        guard ctx.canEvaluatePolicy(.deviceOwnerAuthentication, error: &canErr) else {
            throw .unavailable(canErr?.localizedDescription ?? "Device owner authentication is unavailable on this Mac.")
        }
        do {
            let ok = try await ctx.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
            guard ok else { throw Failure.failed("Device owner authentication did not succeed.") }
        } catch let failure as Failure {
            throw failure
        } catch let la as LAError where la.code == .userCancel || la.code == .appCancel || la.code == .systemCancel {
            throw .cancelled
        } catch {
            throw .failed(error.localizedDescription)
        }
    }
}
