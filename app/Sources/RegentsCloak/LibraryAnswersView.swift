import AppKit
import CloakChat
import PDFKit
import SwiftUI
import UniformTypeIdentifiers

struct LibraryAnswersView: View {
    var askAgent: (@MainActor (String, [LocalFolderRAGHit]) async throws -> String)?
    @State private var settings = AppSettings.standard
    @State private var query = ""
    @State private var hits: [LocalFolderRAGHit] = []
    @State private var answer = ""
    @State private var message = ""
    @State private var searching = false
    @State private var asking = false
    @State private var pickingFolder = false
    @State private var source: LocalFolderRAGHit?
    @State private var work: Task<Void, Never>?

    private var folders: [String] { settings.localContextOptions.approvedFolders }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Library").font(.title.weight(.semibold))
                Spacer()
                Button("Add folder…") { pickingFolder = true }
            }
            Text(folders.isEmpty ? "Choose a folder to search its documents." : folders.map { URL(filePath: $0).lastPathComponent }.joined(separator: " · "))
                .font(.subheadline).foregroundStyle(.secondary)
            HStack {
                TextField("Ask about your documents", text: $query).onSubmit(search)
                Button("Find passages", action: search).disabled(!canSearch)
            }
            if !message.isEmpty { Text(message).foregroundStyle(.secondary) }
            if searching { ProgressView("Searching approved folders…").controlSize(.small) }
            if !hits.isEmpty {
                if askAgent != nil {
                    HStack {
                        Button("Ask local model", action: ask).disabled(asking)
                        if asking { ProgressView().controlSize(.small) }
                    }
                }
                if !answer.isEmpty { Text(answer).textSelection(.enabled) }
                Text("Source passages").font(.headline)
                List(hits) { hit in
                    VStack(alignment: .leading, spacing: 5) {
                        Button(hit.formattedHeader) { source = hit }.buttonStyle(.link)
                        Text(hit.snippet).textSelection(.enabled)
                    }.padding(.vertical, 4)
                }
            }
            Spacer(minLength: 0)
        }
        .padding()
        .fileImporter(isPresented: $pickingFolder, allowedContentTypes: [.folder], allowsMultipleSelection: true) { result in
            do {
                let added = try result.get().map { $0.standardizedFileURL.path }
                if var project = settings.activeProjectProfile {
                    project.approvedFolders = ProjectProfile.deduplicatedPaths(project.approvedFolders + added)
                    settings.saveProjectProfile(project)
                } else {
                    settings.localApprovedFolders += added
                }
            } catch { message = error.localizedDescription }
        }
        .sheet(item: $source) { LibrarySourceView(hit: $0) }
        .onChange(of: folders) { reset(); source = nil }
        .onChange(of: settings.activeProjectProfileID) { reset(); source = nil }
        .onChange(of: settings.securityProfile) { reset(); source = nil }
        .onChange(of: query) { reset() }
        .onDisappear { reset() }
    }

    private var canSearch: Bool {
        !folders.isEmpty && !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !searching
    }

    private func reset() {
        work?.cancel()
        hits = []
        answer = ""
        message = ""
        searching = false
        asking = false
    }

    private func search() {
        guard canSearch else { return }
        reset()
        searching = true
        let text = query
        let roots = folders
        work = Task {
            let found = await Task.detached(priority: .userInitiated) {
                LocalFolderRAGIndex.shared.search(query: text, folders: roots, includeWikilinkNeighbors: false)
            }.value
            guard !Task.isCancelled, query == text, folders == roots else { return }
            hits = found
            searching = false
            message = found.isEmpty ? "No matching passage found." : ""
        }
    }

    private func ask() {
        guard let askAgent, !hits.isEmpty, !asking else { return }
        work?.cancel()
        let text = query
        let sources = hits
        let roots = folders
        asking = true
        message = ""
        answer = ""
        work = Task {
            do {
                let valid = await Task.detached(priority: .userInitiated) {
                    sources.allSatisfy { LocalLibraryOriginal.read($0, folders: roots) != nil }
                }.value
                guard !Task.isCancelled, roots == folders else { return }
                guard valid else {
                    hits = []
                    message = "A source changed. Find the passages again."
                    asking = false
                    return
                }
                let result = try await askAgent(text, sources)
                guard !Task.isCancelled, roots == folders else { return }
                answer = result
            } catch {
                guard !Task.isCancelled else { return }
                message = error.localizedDescription
            }
            asking = false
        }
    }
}


struct LibrarySourceView: View {
    let hit: LocalFolderRAGHit
    @State private var settings = AppSettings.standard
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(hit.formattedHeader).font(.headline).textSelection(.enabled)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            switch LocalLibraryOriginal.read(hit, folders: settings.localContextOptions.approvedFolders) {
            case .pdf(let doc, let selection): LibraryPDFReader(document: doc, selection: selection)
            case .text(let text, let range): LibraryTextReader(text: text, range: range)
            case nil: ContentUnavailableView("Source unavailable", systemImage: "doc", description: Text("The file changed or its folder is no longer approved. Search again to refresh the citation."))
            }
        }.padding().frame(minWidth: 520, minHeight: 380)
    }
}

private struct LibraryPDFReader: NSViewRepresentable {
    let document: PDFDocument
    let selection: PDFSelection
    func makeNSView(context: Context) -> PDFView { PDFView() }
    func updateNSView(_ view: PDFView, context: Context) {
        view.autoScales = true
        view.document = document
        view.setCurrentSelection(selection, animate: false)
        view.go(to: selection)
    }
}

private struct LibraryTextReader: NSViewRepresentable {
    let text: String
    let range: NSRange
    func makeNSView(context: Context) -> NSScrollView { NSTextView.scrollableTextView() }
    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView else { return }
        view.isEditable = false
        view.string = text
        view.setSelectedRange(range)
        view.scrollRangeToVisible(range)
    }
}
