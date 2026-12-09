import SwiftUI

/// Hover/click info popover button used across Chat, Settings, and Funds.
struct InfoButton<Mark: View, Note: View>: View {
    let title: String
    let hint: String?
    let arrowEdge: Edge
    let mark: Mark
    let note: Note
    @State private var showing = false
    @State private var opening: Task<Void, any Error>?

    init(_ title: String, hint: String? = nil, arrowEdge: Edge = .bottom, @ViewBuilder mark: () -> Mark, @ViewBuilder note: () -> Note) {
        self.title = title; self.hint = hint; self.arrowEdge = arrowEdge; self.mark = mark(); self.note = note()
    }

    var body: some View {
        Button { showing = true } label: {
            mark.padding(.horizontal, 6).frame(minWidth: 28, minHeight: 28).contentShape(.rect)
        }
        .buttonStyle(.tactile(Capsule(), pressScale: 0.94)).foregroundStyle(.secondary)
        .accessibilityLabel(title).accessibilityHint(hint ?? "")
        .onHover { inside in
            opening?.cancel()
            guard inside, NSApp.isActive else { return }
            opening = Task {
                try await Task.sleep(for: .milliseconds(400))
                if NSApp.isActive { showing = true }
            }
        }
        .onDisappear { opening?.cancel() }
        .popover(isPresented: $showing, arrowEdge: arrowEdge) { note }
        .padding(.vertical, -6)
    }
}

extension InfoButton where Mark == Image {
    init(_ title: String, hint: String? = nil, arrowEdge: Edge = .bottom, @ViewBuilder note: () -> Note) {
        self.init(title, hint: hint, arrowEdge: arrowEdge, mark: { Image(systemName: "info.circle") }, note: note)
    }
}

extension InfoButton where Mark == Image, Note == NoteText {
    init(_ title: String, note: String, arrowEdge: Edge = .bottom) {
        self.init(title, hint: note, arrowEdge: arrowEdge) { NoteText(text: note) }
    }
}

struct NoteText: View {
    let text: String
    var body: some View {
        Text(text).font(.callout).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            .padding(14).frame(width: 300, alignment: .leading)
    }
}

struct BulletNote: View {
    var lead: String?
    let bullets: [String]
    init(_ lead: String? = nil, bullets: [String]) { self.lead = lead; self.bullets = bullets }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let lead { Text(lead).fontWeight(.medium).fixedSize(horizontal: false, vertical: true) }
            ForEach(bullets, id: \.self) { item in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("•").foregroundStyle(.secondary)
                    Text(item).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .font(.callout).textSelection(.enabled).padding(14).frame(width: 310, alignment: .leading)
    }
}
