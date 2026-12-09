import CloakFFI
import Foundation

public enum OfflineDatasetID: String, CaseIterable, Identifiable, Codable, Sendable {
    case tinfoilkit, kiwix, devdocs, courtlistener
    public var id: String { rawValue }
}

public struct OfflineDatasetFile: Identifiable, Equatable, Sendable {
    public let id, filename, installedName: String; public let url: URL
    public let expectedBytes: Int64; public let minLevel: Int; public let extractTarGz: Bool
    public init(id: String, filename: String, installedName: String? = nil, url: URL, expectedBytes: Int64, minLevel: Int, extractTarGz: Bool = false) {
        self.id = id; self.filename = filename; self.installedName = installedName ?? filename
        self.url = url; self.expectedBytes = expectedBytes; self.minLevel = minLevel; self.extractTarGz = extractTarGz
    }
}

public struct OfflineDatasetTier: Identifiable, Equatable, Decodable, Sendable {
    public let level: Int; public let label, summary: String; public var id: Int { level }
    public init(level: Int, label: String, summary: String) { self.level = level; self.label = label; self.summary = summary }
}

public struct OfflineDataset: Identifiable, Equatable, Sendable {
    public let id: OfflineDatasetID; public let name, subtitle: String
    public let websiteURL, sourceURL: URL; public let sourceLabel: String; public let searchableInLocalMode: Bool
    public let tiers: [OfflineDatasetTier]; public let files: [OfflineDatasetFile]

    public var minLevel: Int { tiers.first?.level ?? 1 }
    public var maxLevel: Int { tiers.last?.level ?? 1 }
    public var hasScaleSlider: Bool { maxLevel > minLevel }
    public func tier(for level: Int) -> OfflineDatasetTier { tiers.first { $0.level == level } ?? tiers[0] }
    public func files(upTo level: Int) -> [OfflineDatasetFile] { files.filter { $0.minLevel <= level } }
    public func totalBytes(upTo level: Int) -> Int64 { files(upTo: level).reduce(0) { $0 + $1.expectedBytes } }
    public func missingFiles(upTo level: Int, installed: Set<String>) -> [OfflineDatasetFile] { files(upTo: level).filter { !installed.contains($0.installedName) } }
    public func missingBytes(upTo level: Int, installed: Set<String>) -> Int64 { missingFiles(upTo: level, installed: installed).reduce(0) { $0 + $1.expectedBytes } }

    public func highestCompleteLevel(installed: Set<String>) -> Int {
        var highest = 0
        for tier in tiers.sorted(by: { $0.level < $1.level }) {
            let required = files(upTo: tier.level)
            if !required.isEmpty && required.allSatisfy({ installed.contains($0.installedName) }) { highest = tier.level } else { break }
        }
        return highest
    }

    public static func formatBytes(_ bytes: Int64) -> String {
        let f = ByteCountFormatter(); f.countStyle = .file; f.isAdaptive = true
        f.allowedUnits = bytes < 1_000_000 ? [.useKB] : (bytes < 1_000_000_000 ? [.useMB] : [.useGB])
        return f.string(fromByteCount: max(bytes, 0))
    }

    private struct RawDataset: Decodable {
        struct RawFile: Decodable { let id, filename, installedName, url: String; let bytes: Int64; let minLevel: Int; let extractTarGz: Bool }
        let id: OfflineDatasetID; let name, subtitleMac, websiteUrl, sourceUrl, sourceLabel: String
        let searchable: Bool; let tiers: [OfflineDatasetTier]; let files: [RawFile]
    }

    public static let all: [OfflineDataset] = {
        guard let data = try? CloakFFI.invokeRawJSONData("models.offline_datasets"),
              let raw = try? JSONDecoder().decode([RawDataset].self, from: data) else { return [] }
        return raw.map { d in
            OfflineDataset(id: d.id, name: d.name, subtitle: d.subtitleMac, websiteURL: URL(string: d.websiteUrl)!,
                           sourceURL: URL(string: d.sourceUrl)!, sourceLabel: d.sourceLabel, searchableInLocalMode: d.searchable,
                           tiers: d.tiers, files: d.files.map { OfflineDatasetFile(id: $0.id, filename: $0.filename, installedName: $0.installedName, url: URL(string: $0.url)!, expectedBytes: $0.bytes, minLevel: $0.minLevel, extractTarGz: $0.extractTarGz) })
        }
    }()

    public static var tinfoilkit: OfflineDataset { all.first { $0.id == .tinfoilkit }! }
    public static var kiwix: OfflineDataset { all.first { $0.id == .kiwix }! }
    public static var devdocs: OfflineDataset { all.first { $0.id == .devdocs }! }
    public static var courtlistener: OfflineDataset { all.first { $0.id == .courtlistener }! }
}
