import CloakControl
import Foundation
import Testing

@Suite("OwnerAuth Signing Re-Auth Gate")
struct OwnerAuthTests {
    @Test("Enforces authentication, reuses 60s grace window, re-prompts on expiry, and surfaces cancellation/failure")
    func graceWindowAndErrorHandling() async throws {
        final class Counter: @unchecked Sendable {
            private let lock = NSLock()
            var prompts: [String] = []
            var nextError: OwnerAuth.Failure?
            var currentTime = Date(timeIntervalSince1970: 1_800_000_000)
            func record(_ reason: String) throws(OwnerAuth.Failure) {
                let err: OwnerAuth.Failure? = lock.withLock {
                    prompts.append(reason)
                    return nextError
                }
                if let err { throw err }
            }
            func setError(_ err: OwnerAuth.Failure?) { lock.withLock { nextError = err } }
            func advance(by seconds: TimeInterval) { lock.withLock { currentTime = currentTime.addingTimeInterval(seconds) } }
            func now() -> Date { lock.withLock { currentTime } }
            func count() -> Int { lock.withLock { prompts.count } }
        }

        let counter = Counter()
        OwnerAuth.invalidateGraceWindow()
        defer { OwnerAuth.invalidateGraceWindow() }

        // 1. First call prompts.
        try await OwnerAuth.authenticateForSigning(
            reason: "Transfer USDC",
            graceWindow: 60,
            now: { counter.now() },
            evaluator: { reason throws(OwnerAuth.Failure) in try counter.record(reason) }
        )
        #expect(counter.count() == 1)

        // 2. Second call within 60s reuses grace window without prompting.
        counter.advance(by: 30)
        try await OwnerAuth.authenticateForSigning(
            reason: "Bridge USDC",
            graceWindow: 60,
            now: { counter.now() },
            evaluator: { reason throws(OwnerAuth.Failure) in try counter.record(reason) }
        )
        #expect(counter.count() == 1)

        // 3. Call after 60s expiry re-prompts.
        counter.advance(by: 31)
        try await OwnerAuth.authenticateForSigning(
            reason: "Top up Venice",
            graceWindow: 60,
            now: { counter.now() },
            evaluator: { reason throws(OwnerAuth.Failure) in try counter.record(reason) }
        )
        #expect(counter.count() == 2)

        // 4. Bypass grace + cancellation surfaces .cancelled without refreshing grace.
        counter.setError(.cancelled)
        do {
            try await OwnerAuth.authenticateForSigning(
                reason: "Cancel check",
                graceWindow: 60,
                bypassGrace: true,
                now: { counter.now() },
                evaluator: { reason throws(OwnerAuth.Failure) in try counter.record(reason) }
            )
            Issue.record("Expected cancellation error")
        } catch {
            #expect(error == .cancelled)
        }
        #expect(counter.count() == 3)
    }
}
