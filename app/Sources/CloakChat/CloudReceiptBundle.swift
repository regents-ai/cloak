import CloakControl
import CloakFFI
import CryptoKit
import Foundation

public struct CloudReceiptBundle: Codable, Equatable, Sendable {
    public struct BuildPosture: Codable, Equatable, Sendable {
        public let release, securityProfile: String
        public let binarySHA256, appleCDHash, appleTeamID, pqKeyFingerprint: String?
        public init(release: String, securityProfile: String, binarySHA256: String? = nil, appleCDHash: String? = nil, appleTeamID: String? = nil, pqKeyFingerprint: String? = nil) {
            self.release = release; self.securityProfile = securityProfile; self.binarySHA256 = binarySHA256
            self.appleCDHash = appleCDHash; self.appleTeamID = appleTeamID; self.pqKeyFingerprint = pqKeyFingerprint
        }
    }

    public struct AttestationSummary: Codable, Equatable, Sendable {
        public let modelID: String; public let checkedAt: Date
        public let tlsProtocol, tlsKeyExchange: String?; public let isHybridPostQuantumTLS: Bool
        public init(modelID: String, checkedAt: Date, tlsProtocol: String? = nil, tlsKeyExchange: String? = nil, isHybridPostQuantumTLS: Bool = false) {
            self.modelID = modelID; self.checkedAt = checkedAt; self.tlsProtocol = tlsProtocol
            self.tlsKeyExchange = tlsKeyExchange; self.isHybridPostQuantumTLS = isHybridPostQuantumTLS
        }
    }

    public struct SignatureSummary: Codable, Equatable, Sendable {
        public let kind: String; public let verified: Bool
        public let signingAlgo, signingAddress, requestHash, responseHash, chatId: String?
        public init(from signature: NearResponseSignature) {
            kind = signature.kind?.rawValue ?? "unverified"; verified = signature.isVerified
            signingAlgo = signature.signingAlgo; signingAddress = signature.signingAddress
            requestHash = signature.requestHash; responseHash = signature.responseHash; chatId = signature.chatId
        }
    }

    public struct Entry: Codable, Equatable, Identifiable, Sendable {
        public var id: UUID { receiptID }
        public let receiptID: UUID; public let sentAt: Date
        public let providerName, modelName, destination, transport: String; public let rewrittenLocally: Bool
        public let replacementCount: Int; public let replacedKinds: [String]; public let restoredPlaceholderCount: Int
        public let outgoingTextSHA256: String; public let priorTurnCount: Int
        public let spendingMethod, spendingDetail: String; public let degradedNotice: String?
        public let nearSignature: SignatureSummary?; public let usage: CloudUsageReceipt?

        public init(from receipt: SentCloudReceipt) {
            receiptID = receipt.turnID; sentAt = receipt.sentAt; providerName = receipt.providerName
            modelName = receipt.modelName; destination = receipt.destination; transport = receipt.transport
            rewrittenLocally = receipt.rewrittenLocally; replacementCount = receipt.replacementCount
            replacedKinds = Array(Set(receipt.replacements.map(\.kind))).sorted()
            restoredPlaceholderCount = receipt.restoredPlaceholderCount
            outgoingTextSHA256 = CloudReceiptBundleExporter.sha256Hex(receipt.outgoingText)
            priorTurnCount = receipt.includedContext.priorTurnCount
            spendingMethod = receipt.spending.method; spendingDetail = receipt.spending.detail
            degradedNotice = receipt.degradedNotice; nearSignature = receipt.nearSignature.map(SignatureSummary.init(from:)); usage = receipt.usage
        }
    }

    public let schemaVersion: Int; public let exportedAt: Date; public let redactionPolicy: String
    public let build: BuildPosture; public let teeAttestation: AttestationSummary?
    public let entries: [Entry]; public let bundleSHA256: String

    public init(exportedAt: Date = .now, build: BuildPosture, teeAttestation: AttestationSummary? = nil, entries: [Entry]) {
        self.schemaVersion = 1; self.exportedAt = exportedAt
        self.redactionPolicy = "Redacted audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted."
        self.build = build; self.teeAttestation = teeAttestation
        self.entries = entries.sorted { $0.sentAt > $1.sentAt }
        self.bundleSHA256 = CloudReceiptBundleExporter.computeDigest(schemaVersion: 1, exportedAt: exportedAt, build: build, teeAttestation: teeAttestation, entries: self.entries)
    }

    public var hasValidIntegrityDigest: Bool {
        CloudReceiptBundleExporter.computeDigest(schemaVersion: schemaVersion, exportedAt: exportedAt, build: build, teeAttestation: teeAttestation, entries: entries) == bundleSHA256
    }

    public var totalReportedDiemMicroUSD: UInt64 { entries.reduce(0) { $0.saturatingAdd($1.usage?.diemCreditsMicroUSD ?? 0) } }
    public var totalReportedUSDCreditsMicroUSD: UInt64 { entries.reduce(0) { $0.saturatingAdd($1.usage?.usdCreditsMicroUSD ?? 0) } }
    public var totalComputeValueMicroUSD: UInt64 { entries.reduce(0) { $0.saturatingAdd($1.usage?.computeValueMicroUSD ?? 0) } }
    public var totalEthSpentGwei: UInt64 { entries.reduce(0) { $0.saturatingAdd($1.usage?.ethSpentGwei ?? 0) } }
    public var unresolvedUsageCount: Int { entries.count { $0.usage.map { $0.status == .unresolved || $0.costSource == .unknown } ?? false } }
    public var accountCreditEntryCount: Int { entries.count { $0.usage?.fundingKind == .accountCredit } }
    public var walletPaymentEntryCount: Int { entries.count { $0.usage?.fundingKind == .walletPayment } }

    public var usageSummaryLine: String? {
        guard entries.contains(where: { $0.usage != nil }) else { return nil }
        let parts = [
            totalReportedDiemMicroUSD > 0 ? "\(SpendReceipt.formatDIEM(microUnits: totalReportedDiemMicroUSD)) DIEM" : nil,
            totalReportedUSDCreditsMicroUSD > 0 ? "\(ArcUSDC(microUnits: totalReportedUSDCreditsMicroUSD).formattedUSD) credits" : nil,
            totalEthSpentGwei > 0 ? UnifiedBalanceSummary.formatETH(gwei: totalEthSpentGwei) : nil,
            totalComputeValueMicroUSD > 0 ? "\(ArcUSDC(microUnits: totalComputeValueMicroUSD).formattedUSD) compute" : nil,
            unresolvedUsageCount > 0 ? "\(unresolvedUsageCount) unresolved" : nil,
        ].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}

public enum CloudReceiptBundleExporter {
    public struct VerificationResult: Equatable, Sendable {
        public let bundle: CloudReceiptBundle; public let digestMatches, unsupportedSchemaVersion: Bool
        public var isValid: Bool { digestMatches && !unsupportedSchemaVersion }
        public var verifiedNearSignatureCount: Int { bundle.entries.count { $0.nearSignature?.verified == true } }
    }

    public static func makeBundle(receipts: [SentCloudReceipt], build: CloudReceiptBundle.BuildPosture, teeAttestation: CloudReceiptBundle.AttestationSummary? = nil, exportedAt: Date = .now) -> CloudReceiptBundle {
        var seen = Set<UUID>()
        let unique = receipts.sorted { $0.sentAt > $1.sentAt }.compactMap { seen.insert($0.turnID).inserted ? CloudReceiptBundle.Entry(from: $0) : nil }
        return CloudReceiptBundle(exportedAt: exportedAt, build: build, teeAttestation: teeAttestation, entries: unique)
    }

    public static func encodeJSON(_ bundle: CloudReceiptBundle) throws -> Data {
        let enc = JSONEncoder(); enc.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]; enc.dateEncodingStrategy = .iso8601
        return try enc.encode(bundle)
    }

    public static func decodeAndVerify(data: Data) throws -> VerificationResult {
        let dec = JSONDecoder(); dec.dateDecodingStrategy = .iso8601
        let bundle = try dec.decode(CloudReceiptBundle.self, from: data)
        return VerificationResult(bundle: bundle, digestMatches: bundle.hasValidIntegrityDigest, unsupportedSchemaVersion: bundle.schemaVersion != 1)
    }

    public static func verifyFile(at url: URL) throws -> VerificationResult { try decodeAndVerify(data: Data(contentsOf: url)) }
    public static func saveOwnerOnly(_ bundle: CloudReceiptBundle, to url: URL) throws { try Places.writeOwnerOnlyAtomically(try encodeJSON(bundle), to: url) }
    public static func sha256Hex(_ text: String) -> String { SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined() }

    static func computeDigest(schemaVersion: Int, exportedAt: Date, build: CloudReceiptBundle.BuildPosture, teeAttestation: CloudReceiptBundle.AttestationSummary?, entries: [CloudReceiptBundle.Entry]) -> String {
        struct CanonicalPayload: Encodable {
            let schemaVersion: Int; let exportedAt: Date; let build: CloudReceiptBundle.BuildPosture
            let teeAttestation: CloudReceiptBundle.AttestationSummary?; let entries: [CloudReceiptBundle.Entry]
        }
        let enc = JSONEncoder(); enc.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]; enc.dateEncodingStrategy = .iso8601
        let bytes = (try? enc.encode(CanonicalPayload(schemaVersion: schemaVersion, exportedAt: exportedAt, build: build, teeAttestation: teeAttestation, entries: entries))) ?? Data()
        return SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
    }
}

public enum FormalVerificationCatalog {
    public struct SpecItem: Identifiable, Equatable, Decodable, Sendable {
        public let id, name, engine, mappedCode: String; public let invariants: [String]
    }
    private struct WireCatalog: Decodable {
        let tlaConfigCount, z3EvaluatedCount, z3UnsupportedCount: Int
        let z3SummaryNote: String; let stateMachines, containmentPolicies: [SpecItem]
    }
    private static let wire: WireCatalog? = try? CloakFFI.invoke("trust_bundle.formal_catalog")
    public static var tlaConfigCount: Int { wire?.tlaConfigCount ?? 89 }
    public static var z3EvaluatedCount: Int { wire?.z3EvaluatedCount ?? 6 }
    public static var z3UnsupportedCount: Int { wire?.z3UnsupportedCount ?? 0 }
    public static var z3SummaryNote: String { wire?.z3SummaryNote ?? "" }
    public static let scopeDisclaimer = "These Everystate TLA+ and OpenShell Z3 specs are verified in the repository's formal/ suite at build/review time, not executed inside the Mac app at runtime. Bounded checks verify stated invariants inside each spec's model bounds; they do not prove the Swift/Rust/Linux code bug-free or replace a security audit."
    public static var stateMachines: [SpecItem] { wire?.stateMachines ?? [] }
    public static var containmentPolicies: [SpecItem] { wire?.containmentPolicies ?? [] }
}
