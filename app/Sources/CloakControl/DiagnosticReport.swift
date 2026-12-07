import CloakFFI
import Foundation

/// Builds a user-initiated, fully inspectable, plain-text diagnostic report strictly on-device.
/// Text redaction is delegated to `cloak-core::diagnostics` via `CloakFFI`.
public enum DiagnosticReport {
    public struct CrashInfo: Sendable, Equatable {
        public let filename: String
        public let date: Date
        public let processName: String
        public let summary: String
    }

    public struct Result: Sendable, Equatable {
        public let text: String
        public let logLineCount: Int
        public let crash: CrashInfo?
    }

    private struct RedactReq: Encodable { let raw: String }
    private struct RedactRes: Decodable { let redacted: String }
    private static let crashPrefixes = ["regentscloak", "cloak-", "llama", "tor-"]

    public static func latestCrash(
        in directory: URL = FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Logs/DiagnosticReports"),
        maxAge: TimeInterval = 7 * 86_400,
        now: Date = .now,
        bundleIdentifier: String? = Bundle.main.bundleIdentifier
    ) -> CrashInfo? {
        guard let urls = try? FileManager.default.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.contentModificationDateKey, .isRegularFileKey],
            options: [.skipsHiddenFiles]
        ) else { return nil }

        let cutoff = now.addingTimeInterval(-maxAge)
        let isProdApp = bundleIdentifier == "sh.regents.cloak"
        let matching: [(URL, Date)] = urls.compactMap { url in
            let ext = url.pathExtension.lowercased()
            let lower = url.lastPathComponent.lowercased()
            guard (ext == "ips" || ext == "crash"),
                  crashPrefixes.contains(where: { lower.hasPrefix($0) }),
                  let values = try? url.resourceValues(forKeys: [.contentModificationDateKey, .isRegularFileKey]),
                  values.isRegularFile == true,
                  let modified = values.contentModificationDate,
                  modified >= cutoff
            else { return nil }
            return (url, modified)
        }.sorted { $0.1 > $1.1 }

        for (candidateURL, modified) in matching {
            guard let raw = try? String(contentsOf: candidateURL, encoding: .utf8) else { continue }
            if isProdApp && isDevOrScratchCrash(raw) { continue }
            let extracted = extractCrashSummary(from: raw, filename: candidateURL.lastPathComponent)
            return CrashInfo(filename: candidateURL.lastPathComponent, date: modified, processName: extracted.processName, summary: redact(extracted.summary))
        }
        return nil
    }

    private static func isDevOrScratchCrash(_ raw: String) -> Bool {
        if raw.contains("sh.regents.cloak.dev") || raw.contains("Cloak Dev.app") { return true }
        guard let newline = raw.firstIndex(of: "\n"),
              let data = raw[raw.index(after: newline)...].data(using: .utf8),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return false }
        let procPath = (json["procPath"] as? String) ?? ""
        let bundleID = (json["bundleInfo"] as? [String: Any])?["CFBundleIdentifier"] as? String
        return bundleID == "sh.regents.cloak.dev" || procPath.contains("/scratch/") || procPath.contains("Cloak Dev.app")
    }

    @concurrent
    public static func generate(
        release: String, build: String, phaseTitle: String, reason: String?,
        rewriterModel: String, rewriterResting: Bool, lastCheckSummary: String,
        statusDetail: String, negotiatedCryptoSummary: String? = nil,
        capabilitiesSummary: String? = nil, minutes: Int = 60
    ) async -> Result {
        let ramGiB = Double(ProcessInfo.processInfo.physicalMemory) / Double(1 << 30)
        #if arch(arm64)
        let arch = "arm64"
        #else
        let arch = "x86_64"
        #endif
        let redactedLogs = redactAndTruncateLogLines(fetchUnifiedLogs(minutes: minutes))
        let crash = latestCrash()

        var lines: [String] = [
            "=== Regents Cloak Diagnostic Report ===",
            "Generated: \(ISO8601DateFormatter().string(from: .now))",
            "Telemetry: none (local user-initiated export)",
            "", "[System & App]",
            "Release: \(release) (\(build))",
            "macOS: \(ProcessInfo.processInfo.operatingSystemVersionString)",
            String(format: "Hardware: %@ · %d cores · %.0f GB RAM", arch, ProcessInfo.processInfo.processorCount, ramGiB),
            "Supervisor: \(redact(phaseTitle))" + (reason.map { " (\(redact($0)))" } ?? ""),
            "Prompt rewriter: \(redact(rewriterModel))\(rewriterResting ? " (unloaded)" : "")",
            "Last check: \(redact(lastCheckSummary))",
            "", "[Status Detail]", redact(statusDetail), "",
        ]
        if let cap = capabilitiesSummary, !cap.isEmpty {
            lines += ["[Hardware & Posture (redacted)]", redact(cap), ""]
        }
        if let crypto = negotiatedCryptoSummary, !crypto.isEmpty {
            lines += ["[Negotiated Crypto Sessions (local only, zero telemetry)]", redact(crypto), ""]
        }
        lines.append("[Recent Cloak Logs (last \(minutes)m, redacted)]")
        lines += redactedLogs.isEmpty ? ["(no log entries found in the last \(minutes) minutes)"] : redactedLogs
        lines += ["", "[Latest Crash Report (last 7 days, redacted)]"]
        if let crash {
            lines += [
                "File: \(redact(crash.filename))",
                "Process: \(redact(crash.processName))",
                "Date: \(ISO8601DateFormatter().string(from: crash.date))",
                crash.summary,
            ]
        } else {
            lines.append("None found in ~/Library/Logs/DiagnosticReports/")
        }
        return Result(text: lines.joined(separator: "\n"), logLineCount: redactedLogs.count, crash: crash)
    }

    public static func redact(_ input: String) -> String {
        (try? CloakFFI.invoke("diagnostics.redact_text", params: RedactReq(raw: input)) as RedactRes)?.redacted ?? input
    }

    public static func extractCrashSummary(from raw: String, filename: String) -> (processName: String, summary: String) {
        let fallbackProcess = filename.split(separator: "-").first.map(String.init) ?? filename
        if let newline = raw.firstIndex(of: "\n"),
           let data = raw[raw.index(after: newline)...].data(using: .utf8),
           let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        {
            let procName = (json["procName"] as? String) ?? fallbackProcess
            var out: [String] = []
            if let ex = json["exception"] as? [String: Any] {
                out.append("Exception: \((ex["type"] as? String) ?? "unknown")" + ((ex["signal"] as? String).map { " (\($0))" } ?? ""))
                if let sub = ex["subtype"] as? String, !sub.isEmpty { out.append("Subtype: \(sub)") }
            }
            if let term = json["termination"] as? [String: Any] {
                if let ind = term["indicator"] as? String, !ind.isEmpty { out.append("Termination: \(ind)") }
                if let reasons = term["reasons"] as? [String], !reasons.isEmpty { out.append("Reasons: \(reasons.joined(separator: "; "))") }
            }
            if let asi = json["asi"] as? [String: [String]] {
                for (key, msgs) in asi.sorted(by: { $0.key < $1.key }) {
                    if let first = msgs.first { out.append("ASI (\(key)): \(first)") }
                }
            }
            let images = (json["usedImages"] as? [[String: Any]]) ?? []
            if let idx = json["faultingThread"] as? Int,
               let threads = json["threads"] as? [[String: Any]], idx >= 0, idx < threads.count
            {
                let thread = threads[idx]
                let name = (thread["name"] as? String) ?? (thread["queue"] as? String)
                out.append("Crashed thread #\(idx)" + (name.map { " (\($0))" } ?? "") + ":")
                for (i, frame) in ((thread["frames"] as? [[String: Any]]) ?? []).prefix(25).enumerated() {
                    let imgIdx = frame["imageIndex"] as? Int
                    let imgName = (imgIdx != nil && imgIdx! >= 0 && imgIdx! < images.count) ? ((images[imgIdx!]["name"] as? String) ?? "image#\(imgIdx!)") : "?"
                    let symbol = (frame["symbol"] as? String) ?? "0x\(String(frame["imageOffset"] as? Int ?? 0, radix: 16))"
                    let offset = frame["symbolLocation"].map { " + \($0)" } ?? ""
                    out.append(String(format: "  %2d  %-26s %@", i, (imgName as NSString).utf8String!, "\(symbol)\(offset)"))
                }
            }
            if !out.isEmpty { return (procName, out.joined(separator: "\n")) }
        }
        return (fallbackProcess, raw.split(separator: "\n", omittingEmptySubsequences: false).prefix(50).joined(separator: "\n"))
    }

    public static func redactAndTruncateLogLines(_ lines: [String], maxLines: Int = 120, maxLineLength: Int = 240) -> [String] {
        Array(lines.suffix(maxLines)).map { raw in
            let scrubbed = redact(raw)
            return scrubbed.count > maxLineLength ? String(scrubbed.prefix(maxLineLength)) + "…" : scrubbed
        }
    }

    public static func runProcessWithTimeout(
        executableURL: URL, arguments: [String], timeoutSeconds: Double = 5.0
    ) -> (data: Data, timedOut: Bool, launchError: String?) {
        let process = Process()
        process.executableURL = executableURL; process.arguments = arguments
        let out = Pipe(); process.standardOutput = out; process.standardError = FileHandle.nullDevice
        do { try process.run() } catch { return (Data(), false, error.localizedDescription) }

        final class Collector: @unchecked Sendable { let lock = NSLock(); var data = Data() }
        let collector = Collector(); let readDone = DispatchSemaphore(value: 0); let handle = out.fileHandleForReading
        DispatchQueue.global(qos: .utility).async {
            while true {
                let chunk = handle.availableData
                if chunk.isEmpty { break }
                collector.lock.withLock { collector.data.append(chunk) }
            }
            readDone.signal()
        }
        var timedOut = false
        if readDone.wait(timeout: .now() + .milliseconds(max(50, Int(timeoutSeconds * 1000)))) == .timedOut {
            timedOut = true
            if process.isRunning { process.terminate() }
            if readDone.wait(timeout: .now() + .milliseconds(250)) == .timedOut {
                if process.isRunning { kill(process.processIdentifier, SIGKILL) }
                _ = readDone.wait(timeout: .now() + .milliseconds(250))
            }
        } else {
            process.waitUntilExit()
        }
        try? handle.close()
        return (collector.lock.withLock { collector.data }, timedOut, nil)
    }

    private static func fetchUnifiedLogs(minutes: Int) -> [String] {
        let result = runProcessWithTimeout(
            executableURL: URL(fileURLWithPath: "/usr/bin/log"),
            arguments: [
                "show", "--last", "\(max(1, minutes))m", "--info", "--style", "compact", "--predicate",
                #"subsystem == "sh.regents.cloak.app" AND process != "swiftpm-testing-helper" AND process != "xctest""#,
            ]
        )
        if let err = result.launchError { return ["(unable to read macOS unified log: \(err))"] }
        guard let text = String(data: result.data, encoding: .utf8) else {
            return result.timedOut ? ["(macOS unified log collection timed out after 5s)"] : []
        }
        var lines = text.split(separator: "\n", omittingEmptySubsequences: true).map(String.init)
            .filter { !$0.hasPrefix("Filtering the log data") && !$0.hasPrefix("Timestamp") }
        if result.timedOut { lines.append("(macOS unified log collection timed out after 5s — partial logs shown)") }
        return lines
    }
}
