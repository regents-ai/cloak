import SwiftUI

/// This release's notes, in the release's own words: the bullets of
/// app/release-notes.md, which app/build.sh copies into the bundle. Chat
/// shows them once after an update, and so does the window that says Cloak
/// is up to date, so nobody is sent to a web page to learn what changed.
struct ReleaseNotes: Equatable {
    let version: String
    let lines: [String]

    /// The bundled notes, when their title names the running release.
    static let current: ReleaseNotes? = {
        guard let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String,
              let url = Bundle.main.url(forResource: "release-notes", withExtension: "md"),
              let text = try? String(contentsOf: url, encoding: .utf8)
        else { return nil }
        return ReleaseNotes(version: version, text: text)
    }()

    /// Reads the file's shape: a title naming the release ("Cloak 0.6.11
    /// Beta for Mac"), then one bullet per change, a longer one carried on
    /// indented lines. Notes written for another release are not this
    /// release's news, so they give nothing.
    init?(version: String, text: String) {
        let rows = text.split(separator: "\n", omittingEmptySubsequences: true)
        guard let title = rows.first, title.split(separator: " ").contains(where: { $0 == version }) else { return nil }
        var lines: [String] = []
        for row in rows.dropFirst() {
            if row.hasPrefix("- ") {
                lines.append(String(row.dropFirst(2)))
            } else if !lines.isEmpty {
                lines[lines.count - 1] += " " + row.trimmingCharacters(in: .whitespaces)
            }
        }
        guard !lines.isEmpty else { return nil }
        self.version = version
        self.lines = lines
    }
}

/// The release's first three changes, one to a row.
struct ReleaseNotesLines: View {
    let notes: ReleaseNotes

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(notes.lines.prefix(3), id: \.self) { line in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("•")
                        .accessibilityHidden(true)
                    Text(line)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
