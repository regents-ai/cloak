import SwiftUI

/// Bundled release notes parsed from `release-notes.md` when matching the running version.
struct ReleaseNotes: Equatable {
    let version: String; let lines: [String]

    static let current: ReleaseNotes? = {
        guard let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String,
              let url = Bundle.main.url(forResource: "release-notes", withExtension: "md"),
              let text = try? String(contentsOf: url, encoding: .utf8) else { return nil }
        return ReleaseNotes(version: version, text: text)
    }()

    init?(version: String, text: String) {
        let rows = text.split(separator: "\n", omittingEmptySubsequences: true)
        guard let title = rows.first, title.split(separator: " ").contains(where: { $0 == version }) else { return nil }
        var lines: [String] = []
        for row in rows.dropFirst() {
            if row.hasPrefix("- ") { lines.append(String(row.dropFirst(2))) }
            else if !lines.isEmpty { lines[lines.count - 1] += " " + row.trimmingCharacters(in: .whitespaces) }
        }
        guard !lines.isEmpty else { return nil }
        self.version = version; self.lines = lines
    }
}

struct ReleaseNotesLines: View {
    let notes: ReleaseNotes
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(notes.lines.prefix(3), id: \.self) { line in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("•").accessibilityHidden(true)
                    Text(line).fixedSize(horizontal: false, vertical: true)
                }
            }
        }.foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
    }
}
