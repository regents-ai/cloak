import CloakChat
import SwiftUI

/// The library shares the active project with Local Access. A saved copy can
/// always be opened here, including when its website or helper is unavailable.
struct SavedWebsitesSection: View {
    let settings: AppSettings
    let projectID: UUID?
    @Binding var importing: Bool
    @State private var sites: [SavedWebsite] = []
    @State private var unreadable = 0
    @State private var error: String?
    @State private var reading: SavedWebsite?
    @State private var deleting: SavedWebsite?

    private var library: WebsiteLibrary { WebsiteLibrary(projectID: projectID) }

    var body: some View {
        Section {
            LabeledContent {
                Button("Import website…") { importing = true }
            } label: {
                Label("Saved websites", systemImage: "books.vertical")
            }
            if sites.isEmpty && unreadable == 0 {
                Text("Paste a website address to save pages you can read offline.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            ForEach(sites) { site in
                HStack {
                    Button { reading = site } label: {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(verbatim: site.title).lineLimit(1)
                            Text("\(site.pages.count) \(site.pages.count == 1 ? "page" : "pages") · \(site.saved.formatted(date: .abbreviated, time: .omitted))")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("Open the offline copy")
                    Menu {
                        Button("Read offline") { reading = site }
                        Button(settings.websiteFolderEnabled(library.folder(site).path, projectID: projectID)
                               ? "Stop using in Local AI" : "Use in Local AI") {
                            let path = library.folder(site).path
                            settings.setWebsiteFolder(path, projectID: projectID, enabled: !settings.websiteFolderEnabled(path, projectID: projectID))
                        }
                        Divider()
                        Button("Delete saved copy…", role: .destructive) { deleting = site }
                    } label: { Image(systemName: "ellipsis.circle") }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                    .accessibilityLabel("Actions for \(site.title)")
                }
            }
            if unreadable > 0 {
                Text("Cloak couldn’t read \(unreadable) saved \(unreadable == 1 ? "website" : "websites").")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if let error { Text(verbatim: error).font(.callout).foregroundStyle(.red) }
        } header: {
            Text(settings.activeProjectProfile.map { "Websites in \($0.name)" } ?? "Website library")
        }
        .task { reload() }
        .sheet(isPresented: $importing) {
            WebsiteImportSheet(library: library) { site, useInChat in
                if useInChat { settings.setWebsiteFolder(library.folder(site).path, projectID: projectID, enabled: true) }
                reload()
            }
        }
        .sheet(item: $reading) { site in
            OfflineWebsiteReader(site: site, library: library)
        }
        .confirmationDialog("Delete this saved website?", isPresented: Binding(
            get: { deleting != nil }, set: { if !$0 { deleting = nil } }
        ), presenting: deleting) { site in
            Button("Delete saved copy", role: .destructive) {
                do {
                    try library.delete(site)
                    settings.setWebsiteFolder(library.folder(site).path, projectID: projectID, enabled: false)
                    reload()
                } catch { self.error = error.localizedDescription }
            }
        } message: { site in
            Text("The offline copy of “\(site.title)” will be removed from this Mac.")
        }
    }

    private func reload() {
        do {
            (sites, unreadable) = try library.list()
            error = nil
        } catch { self.error = error.localizedDescription }
    }
}

private extension AppSettings {
    func websiteFolderEnabled(_ path: String, projectID: UUID?) -> Bool {
        if let projectID { return projectProfiles.first { $0.id == projectID }?.approvedFolders.contains(path) == true }
        return localApprovedFolders.contains(path)
    }

    func setWebsiteFolder(_ path: String, projectID: UUID?, enabled: Bool) {
        if let projectID {
            guard var project = projectProfiles.first(where: { $0.id == projectID }) else { return }
            project.approvedFolders.removeAll { $0 == path }
            if enabled { project.approvedFolders.append(path) }
            saveProjectProfile(project)
        } else {
            var folders = localApprovedFolders.filter { $0 != path }
            if enabled { folders.append(path) }
            localApprovedFolders = folders
        }
        if !enabled {
            Task.detached(priority: .utility) {
                LocalFolderRAGIndex.shared.removeFiles(in: URL(filePath: path, directoryHint: .isDirectory))
            }
        }
    }
}

private struct WebsiteImportSheet: View {
    let library: WebsiteLibrary
    let didSave: (SavedWebsite, Bool) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var session = WebsiteImportSession()
    @State private var address = ""
    @State private var method = Method.page
    @State private var selected = 0
    @State private var useInChat = false
    @FocusState private var focusAddress: Bool

    private enum Method: String, CaseIterable { case page = "This page", site = "Linked pages", interactive = "Interactive page" }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(session.preview == nil ? "Import website" : "Preview website").font(.title2.weight(.semibold))
            if let preview = session.preview {
                Text("\(preview.pages.count) \(preview.pages.count == 1 ? "page ready" : "pages ready") to save")
                    .foregroundStyle(.secondary)
                if !preview.warnings.isEmpty {
                    DisclosureGroup("Import notes (\(preview.warnings.count))") {
                        ScrollView {
                            VStack(alignment: .leading) {
                                ForEach(preview.warnings.indices, id: \.self) { index in Text(verbatim: preview.warnings[index]) }
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }.frame(maxHeight: 65)
                    }.font(.callout)
                }
                let page = preview.pages[selected]
                WebsitePageView(titles: preview.pages.map { $0.title.isEmpty ? $0.url : $0.title },
                                selected: $selected, source: page.url, text: page.text)
                Toggle("Use this website in Local AI", isOn: $useInChat)
                    .disabled(session.phase == .saving)
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Website address").font(.headline)
                    TextField("https://example.com", text: $address)
                        .textFieldStyle(.roundedBorder).accessibilityLabel("Website address")
                        .focused($focusAddress).disabled(session.phase != .entry)
                }
                Picker("What to save", selection: $method) {
                    ForEach(Method.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }.pickerStyle(.segmented).disabled(session.phase != .entry)
                Text(helpText).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                if session.phase != .entry && session.phase != .browsing {
                    HStack { ProgressView().controlSize(.small); Text(progressText) }.accessibilityElement(children: .combine)
                }
            }
            if let error = session.error {
                Label(error, systemImage: "exclamationmark.circle").font(.callout).foregroundStyle(.red)
                    .textSelection(.enabled)
            }
            Divider()
            HStack {
                Button("Cancel", role: .cancel) { session.cancel(); dismiss() }
                    .keyboardShortcut(.cancelAction).disabled(session.phase == .saving)
                Spacer()
                if session.preview != nil {
                    Button(session.phase == .saving ? "Saving…" : "Save website") { save() }
                        .keyboardShortcut(.defaultAction).disabled(session.phase == .saving)
                } else if session.phase == .browsing {
                    Button("Capture page") { session.capture() }.keyboardShortcut(.defaultAction)
                } else {
                    Button(actionLabel) { start() }
                        .keyboardShortcut(.defaultAction)
                        .disabled(session.phase != .entry || address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
        .padding(22).frame(width: 535)
        .interactiveDismissDisabled(session.phase == .saving)
        .onAppear { focusAddress = true }
        .onDisappear { session.cancel() }
    }

    private var helpText: String {
        if session.phase == .browsing { return "Navigate in the browser, then return here and capture the page you want to keep." }
        switch method {
        case .page: return "Cloak connects directly to this website to copy the page text for offline reading."
        case .site: return "Cloak connects directly to this website and follows links within this part of the site, up to 25 pages."
        case .interactive: return "A fresh browser window connects directly to the website. Navigate or reveal the content you want to save."
        }
    }

    private var actionLabel: String {
        switch method {
        case .page: "Preview page"
        case .site: "Preview pages"
        case .interactive: "Open browser"
        }
    }

    private var progressText: String {
        switch session.phase {
        case .opening: "Opening browser…"
        case .capturing: "Capturing visible text…"
        default: "Reading website…"
        }
    }

    private func start() {
        let value = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let absolute = value.contains("://") ? value : "https://" + value
        guard let parts = URLComponents(string: absolute), ["http", "https"].contains(parts.scheme?.lowercased() ?? ""),
              let host = parts.host, !host.isEmpty, parts.user == nil, parts.password == nil, let url = parts.url else {
            session.error = "Enter an http or https website address."
            focusAddress = true
            return
        }
        selected = 0
        session.start(url: url, scope: method == .site ? "site" : "page", interactive: method == .interactive)
    }

    private func save() {
        guard let preview = session.preview else { return }
        session.phase = .saving
        Task {
            do {
                let library = library
                let site = try await Task.detached(priority: .userInitiated) { try library.save(preview) }.value
                didSave(site, useInChat)
                dismiss()
            } catch {
                session.error = error.localizedDescription
                session.phase = .preview
            }
        }
    }
}

private struct WebsitePageView: View {
    let titles: [String]
    @Binding var selected: Int
    let source: String
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if titles.count > 1 {
                Picker("Page", selection: $selected) {
                    ForEach(titles.indices, id: \.self) { i in Text(verbatim: titles[i]).tag(i) }
                }.accessibilityLabel("Choose a saved page")
            } else if let title = titles.first {
                Text(verbatim: title).font(.headline).lineLimit(2)
            }
            Text(verbatim: source).font(.caption).foregroundStyle(.secondary).textSelection(.enabled).lineLimit(2)
            ScrollView {
                AnswerText(text: text)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityLabel("Page content")
            }
            .id(selected)
            .frame(minHeight: 125, idealHeight: 220, maxHeight: 285)
            .background(.background.secondary, in: RoundedRectangle(cornerRadius: 8))
        }
    }
}

private struct OfflineWebsiteReader: View {
    let site: SavedWebsite
    let library: WebsiteLibrary
    @Environment(\.dismiss) private var dismiss
    @State private var selected = 0
    @State private var text = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label("Saved website", systemImage: "books.vertical").font(.title2.weight(.semibold))
            WebsitePageView(titles: site.pages.map(\.title), selected: $selected, source: site.pages[selected].url, text: text)
            HStack {
                Text("Saved \(site.saved.formatted(date: .abbreviated, time: .shortened))")
                    .font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(22).frame(width: 535)
        .task(id: selected) {
            do { text = try library.read(site, page: selected) }
            catch { text = "This saved page couldn’t be read. \(error.localizedDescription)" }
        }
    }
}
