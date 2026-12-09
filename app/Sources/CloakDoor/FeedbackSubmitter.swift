import CloakChat
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

public enum FeedbackKind: String, Sendable { case feedback, bugReport = "bug_report", screenshot }

public struct FeedbackAttachmentPayload: Sendable {
    public let filename: String, data: Data, isCurrentScreen: Bool
    public init(filename: String, data: Data, isCurrentScreen: Bool = false) {
        self.filename = filename; self.data = data; self.isCurrentScreen = isCurrentScreen
    }
}

public struct FeedbackSubmissionRequest: Sendable {
    public let kind: FeedbackKind, message: String, appVersion: String, activeView: String?, attachments: [FeedbackAttachmentPayload]
    public init(kind: FeedbackKind, message: String, appVersion: String, activeView: String? = nil, attachments: [FeedbackAttachmentPayload] = []) {
        self.kind = kind; self.message = message; self.appVersion = appVersion; self.activeView = activeView; self.attachments = attachments
    }
}

public struct FeedbackSubmissionReceipt: Sendable, Decodable, Equatable {
    public let ok: Bool, id: String, riskLevel: String, attachmentCount: Int, secretsRedacted: Bool, message: String
    enum CodingKeys: String, CodingKey {
        case ok, id, message, riskLevel = "risk_level", attachmentCount = "attachment_count", secretsRedacted = "secrets_redacted"
    }
}

public enum FeedbackSubmitError: LocalizedError, Equatable, Sendable {
    case blockedByLocalOnlyProfile, emptySubmission, secretsDetected([String]), tooManyImages(max: Int)
    case invalidImage(name: String), imageTooLarge(name: String), totalImagesTooLarge
    case rateLimited(retryAfterSeconds: Int?), serverRejected(status: Int, message: String), networkError(String)

    public var errorDescription: String? {
        switch self {
        case .blockedByLocalOnlyProfile: "Sending feedback is blocked in Local only mode. Switch Security Profile or use Save Package… locally."
        case .emptySubmission: "Enter feedback text or attach an image before sending."
        case .secretsDetected(let kinds): "Blocked send: detected possible secrets (\(kinds.joined(separator: ", "))). Remove or scrub them first."
        case .tooManyImages(let max): "Direct send supports at most \(max) images per submission."
        case .invalidImage(let name): "Could not prepare \(name) as a valid PNG or JPEG image."
        case .imageTooLarge(let name): "\(name) exceeds the 4 MB per-image limit even after compression."
        case .totalImagesTooLarge: "Attached images exceed the 10 MB total direct-send limit."
        case .rateLimited(let s): s.map { "Too many feedback submissions. Try again in \($0)s." } ?? "Too many feedback submissions. Please try again shortly."
        case .serverRejected(_, let message): message
        case .networkError(let detail): "Could not reach Regents Sentinel: \(detail)"
        }
    }
}

public struct PreparedFeedbackImage: Sendable {
    public let filename: String, contentType: String, data: Data, isCurrentScreen: Bool
}

public enum FeedbackSubmitter {
    public static let productionEndpoint = URL(string: "https://sentinel.regents.sh/api/feedback")!
    public static let maxDirectImages = 4, maxSingleImageBytes = 4 * 1024 * 1024
    public static let maxTotalImageBytes = 10 * 1024 * 1024, maxMessageCharacters = 8_000, maxImageEdgePixels = 4_096

    public static func resolvedEndpoint(environment: [String: String] = ProcessInfo.processInfo.environment) -> URL {
        #if DEBUG
        if let raw = environment["CLOAK_FEEDBACK_ENDPOINT"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           let url = URL(string: raw), let scheme = url.scheme?.lowercased(), let host = url.host?.lowercased(),
           scheme == "https" || (scheme == "http" && ["127.0.0.1", "localhost", "::1"].contains(host)) { return url }
        #endif
        return productionEndpoint
    }

    public static func prepareImage(_ payload: FeedbackAttachmentPayload) throws(FeedbackSubmitError) -> PreparedFeedbackImage {
        let baseName = sanitizeFilename(payload.filename)
        let opts = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithData(payload.data as CFData, opts),
              let cgImage = CGImageSourceCreateImageAtIndex(source, 0, opts) else { throw .invalidImage(name: baseName) }
        let sized = downscaleIfNeeded(cgImage, maxEdge: maxImageEdgePixels)
        if (payload.isCurrentScreen || baseName.lowercased().hasSuffix(".png")),
           let png = encodeImage(sized, type: UTType.png.identifier as CFString, quality: nil), png.count <= maxSingleImageBytes {
            return PreparedFeedbackImage(filename: ensureExtension(baseName, ext: "png"), contentType: "image/png", data: png, isCurrentScreen: payload.isCurrentScreen)
        }
        var candidate = sized
        for maxEdge in [maxImageEdgePixels, 2_560, 1_920, 1_280] {
            if candidate.width > maxEdge || candidate.height > maxEdge { candidate = downscaleIfNeeded(candidate, maxEdge: maxEdge) }
            for quality in [0.86, 0.72, 0.58] {
                if let jpg = encodeImage(candidate, type: UTType.jpeg.identifier as CFString, quality: quality), jpg.count <= maxSingleImageBytes {
                    return PreparedFeedbackImage(filename: ensureExtension(baseName, ext: "jpg"), contentType: "image/jpeg", data: jpg, isCurrentScreen: payload.isCurrentScreen)
                }
            }
        }
        throw .imageTooLarge(name: baseName)
    }

    public static func buildRequest(
        _ submission: FeedbackSubmissionRequest, securityProfile: SecurityProfile,
        endpoint: URL = resolvedEndpoint(), boundary: String = "CloakFeedback-\(UUID().uuidString.replacingOccurrences(of: "-", with: ""))"
    ) throws(FeedbackSubmitError) -> URLRequest {
        if securityProfile != .privateCloud { throw .blockedByLocalOnlyProfile }
        let trimmed = String(submission.message.trimmingCharacters(in: .whitespacesAndNewlines).prefix(maxMessageCharacters))
        if trimmed.isEmpty && submission.attachments.isEmpty { throw .emptySubmission }
        let findings = PrivacyShield.detectSecrets(in: trimmed)
        if !findings.isEmpty {
            var seen = Set<String>()
            throw .secretsDetected(findings.map(\.kind).filter { seen.insert($0).inserted })
        }
        if submission.attachments.count > maxDirectImages { throw .tooManyImages(max: maxDirectImages) }
        var prepared: [PreparedFeedbackImage] = [], total = 0
        for item in submission.attachments {
            let clean = try prepareImage(item)
            total += clean.data.count
            if total > maxTotalImageBytes { throw .totalImagesTooLarge }
            prepared.append(clean)
        }
        var body = Data()
        let appendField = { (name: String, value: String) in
            body.append(Data("--\(boundary)\r\nContent-Disposition: form-data; name=\"\(name)\"\r\n\r\n\(value)\r\n".utf8))
        }
        appendField("kind", submission.kind.rawValue); appendField("message", trimmed)
        appendField("app_version", String(submission.appVersion.prefix(64))); appendField("platform", "macos")
        if let v = submission.activeView, !v.isEmpty { appendField("active_view", String(v.prefix(80))) }
        if !prepared.isEmpty, let metaData = try? JSONSerialization.data(withJSONObject: prepared.map { ["is_current_screen": $0.isCurrentScreen] }),
           let metaStr = String(data: metaData, encoding: .utf8) { appendField("image_meta", metaStr) }
        for img in prepared {
            body.append(Data("--\(boundary)\r\nContent-Disposition: form-data; name=\"images[]\"; filename=\"\(img.filename)\"\r\nContent-Type: \(img.contentType)\r\n\r\n".utf8))
            body.append(img.data); body.append(Data("\r\n".utf8))
        }
        body.append(Data("--\(boundary)--\r\n".utf8))
        var req = URLRequest(url: endpoint)
        req.httpMethod = "POST"; req.timeoutInterval = 30; req.httpBody = body
        req.setValue("multipart/form-data; boundary=\(boundary)", forHTTPHeaderField: "Content-Type")
        req.setValue("application/json", forHTTPHeaderField: "Accept")
        req.setValue("RegentsCloak/\(submission.appVersion) (macOS)", forHTTPHeaderField: "User-Agent")
        return req
    }

    public static func submit(_ submission: FeedbackSubmissionRequest, securityProfile: SecurityProfile, endpoint: URL = resolvedEndpoint()) async throws(FeedbackSubmitError) -> FeedbackSubmissionReceipt {
        let request = try buildRequest(submission, securityProfile: securityProfile, endpoint: endpoint)
        let config = URLSessionConfiguration.ephemeral
        config.httpCookieAcceptPolicy = .never; config.httpShouldSetCookies = false; config.urlCache = nil
        config.timeoutIntervalForRequest = 30; config.timeoutIntervalForResource = 45
        let session = URLSession(configuration: config, delegate: NoRedirectSessionDelegate(), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        let data: Data, response: URLResponse
        do { (data, response) = try await session.data(for: request) } catch { throw .networkError(error.localizedDescription) }
        guard let http = response as? HTTPURLResponse else { throw .networkError("Unexpected non-HTTP response.") }
        if (200..<300).contains(http.statusCode) {
            do { return try JSONDecoder().decode(FeedbackSubmissionReceipt.self, from: data) }
            catch { throw .serverRejected(status: http.statusCode, message: "Invalid receipt from Sentinel.") }
        }
        if http.statusCode == 429 { throw .rateLimited(retryAfterSeconds: http.value(forHTTPHeaderField: "Retry-After").flatMap(Int.init)) }
        struct ErrEnv: Decodable { struct Inner: Decodable { let message: String? }; let error: Inner? }
        let msg = (try? JSONDecoder().decode(ErrEnv.self, from: data).error?.message) ?? "Sentinel returned HTTP \(http.statusCode)."
        throw .serverRejected(status: http.statusCode, message: msg)
    }

    private static func encodeImage(_ image: CGImage, type: CFString, quality: Double?) -> Data? {
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out, type, 1, nil) else { return nil }
        let props = quality.map { [kCGImageDestinationLossyCompressionQuality: $0] as CFDictionary }
        CGImageDestinationAddImage(dest, image, props)
        return CGImageDestinationFinalize(dest) ? (out as Data) : nil
    }

    private static func downscaleIfNeeded(_ image: CGImage, maxEdge: Int) -> CGImage {
        let longest = max(image.width, image.height)
        guard longest > maxEdge, longest > 0 else { return image }
        let scale = Double(maxEdge) / Double(longest)
        let w = max(1, Int((Double(image.width) * scale).rounded())), h = max(1, Int((Double(image.height) * scale).rounded()))
        let cs = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: cs, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return image }
        ctx.interpolationQuality = .high; ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        return ctx.makeImage() ?? image
    }

    private static func sanitizeFilename(_ raw: String) -> String {
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-")
        let cleaned = String((raw as NSString).lastPathComponent.unicodeScalars.map { allowed.contains($0) ? Character($0) : "_" })
        let trimmed = cleaned.trimmingCharacters(in: CharacterSet(charactersIn: "._"))
        return trimmed.isEmpty ? "screenshot" : String(trimmed.prefix(64))
    }

    private static func ensureExtension(_ filename: String, ext: String) -> String {
        let base = (filename as NSString).deletingPathExtension
        return "\(base.isEmpty ? "screenshot" : base).\(ext)"
    }
}

private final class NoRedirectSessionDelegate: NSObject, URLSessionTaskDelegate, Sendable {
    func urlSession(_ s: URLSession, task: URLSessionTask, willPerformHTTPRedirection r: HTTPURLResponse, newRequest n: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}
