import AppKit
import CloakControl
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

/// Attached user image inside Feedback & Bug Report (enforced <= 25 MB total).
struct FeedbackImageAttachment: Identifiable {
    let id = UUID()
    let name: String
    let data: Data
    let thumbnail: NSImage
    var isCurrentScreen: Bool = false
}

/// Captures the current Cloak NSWindow's content view into PNG bytes locally without Screen Recording permissions.
@MainActor
enum CloakWindowSnapshot {
    static func captureActiveWindow() -> (image: NSImage, pngData: Data)? {
        guard let window = NSApp.keyWindow ?? NSApp.mainWindow ?? NSApp.windows.first(where: { $0.isVisible && !($0 is NSPanel) }),
              let view = window.contentView else { return nil }
        let bounds = view.bounds
        guard bounds.width > 1, bounds.height > 1,
              let rep = view.bitmapImageRepForCachingDisplay(in: bounds) else { return nil }
        view.cacheDisplay(in: bounds, to: rep)
        guard let png = rep.representation(using: .png, properties: [:]) else { return nil }
        let img = NSImage(size: bounds.size)
        img.addRepresentation(rep)
        return (img, png)
    }
}

/// Crisp vector X brand glyph linking out to x.com/regents_sh.
struct XBrandIcon: View {
    var size: CGFloat = 14
    var body: some View {
        Canvas { ctx, sz in
            let w = sz.width, h = sz.height
            var p = Path()
            p.move(to: CGPoint(x: w * 0.76, y: h * 0.08))
            p.addLine(to: CGPoint(x: w * 0.91, y: h * 0.08))
            p.addLine(to: CGPoint(x: w * 0.58, y: h * 0.45))
            p.addLine(to: CGPoint(x: w * 0.96, y: h * 0.92))
            p.addLine(to: CGPoint(x: w * 0.66, y: h * 0.92))
            p.addLine(to: CGPoint(x: w * 0.43, y: h * 0.62))
            p.addLine(to: CGPoint(x: w * 0.16, y: h * 0.92))
            p.addLine(to: CGPoint(x: w * 0.01, y: h * 0.92))
            p.addLine(to: CGPoint(x: w * 0.36, y: h * 0.52))
            p.addLine(to: CGPoint(x: w * 0.00, y: h * 0.08))
            p.addLine(to: CGPoint(x: w * 0.31, y: h * 0.08))
            p.addLine(to: CGPoint(x: w * 0.52, y: h * 0.35))
            p.closeSubpath()
            ctx.fill(p, with: .foreground)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// Reusable bottom-right floating bug report button overlay attached to every main Cloak window.
private struct BugReportCornerOverlay: ViewModifier {
    @State private var showingSheet = false
    @State private var capturedScreen: (image: NSImage, pngData: Data)?
    @State private var hovering = false

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottomTrailing) {
                Button {
                    capturedScreen = CloakWindowSnapshot.captureActiveWindow()
                    showingSheet = true
                } label: {
                    Image(systemName: "ladybug.fill")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(hovering ? Color.primary : Color.secondary)
                        .frame(width: 30, height: 30)
                        .background(.ultraThinMaterial, in: Circle())
                        .overlay(Circle().stroke(Color.primary.opacity(hovering ? 0.24 : 0.12), lineWidth: 1))
                        .shadow(color: .black.opacity(0.16), radius: 4, y: 2)
                }
                .buttonStyle(.plain)
                .onHover { hovering = $0 }
                .accessibilityLabel("Feedback & Bug Report")
                .tip("Feedback & Bug Report")
                .padding(.trailing, 14)
                .padding(.bottom, 14)
            }
            .sheet(isPresented: $showingSheet) {
                FeedbackBugReportSheet(initialScreenCapture: capturedScreen, onClose: { showingSheet = false })
            }
    }
}

extension View {
    func bugReportCornerButton() -> some View { modifier(BugReportCornerOverlay()) }
}

/// Unified Feedback & Bug Report modal opened from the bottom-right bug icon on every screen.
struct FeedbackBugReportSheet: View {
    static let maxAttachmentBytes = 25 * 1024 * 1024
    static let release = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.8.0"
    static let patchbayURLString = "https://regents.sh/patchbay/cloak"
    static let patchbayURL = URL(string: patchbayURLString)!
    static let xURL = URL(string: "https://x.com/regents_sh")!
    static let email = "build@regents.sh"

    let initialScreenCapture: (image: NSImage, pngData: Data)?
    let onClose: () -> Void

    @State private var feedbackText = ""
    @State private var attachments: [FeedbackImageAttachment] = []
    @State private var screenCapture: (image: NSImage, pngData: Data)?
    @State private var attachmentError: String?
    @State private var statusMessage: String?
    @State private var copiedURL = false
    @State private var copiedAgentPrompt = false
    @State private var copiedScreenImage = false
    @State private var copiedText = false
    @State private var showingDiagnostics = false

    private var totalAttachmentBytes: Int { attachments.reduce(0) { $0 + $1.data.count } }
    private var hasScreenAttached: Bool { attachments.contains(where: \.isCurrentScreen) }

    private var agentPrompt: String {
        let note = feedbackText.trimmingCharacters(in: .whitespacesAndNewlines)
        let extra = note.isEmpty ? "Ask me what I was doing, what happened and what I expected, and post exactly that." : "Include this feedback: \"\(note)\"."
        return "Post my feedback about the Regents Cloak Mac app, version \(Self.release), on Patchbay at \(Self.patchbayURLString). \(extra) Leave out keys, passwords, wallet addresses and what my chats said."
    }

    var body: some View {
        ActionSheetChrome(
            title: "Feedback & Bug Report",
            subtitle: "Cloak \(Self.release) · Nothing leaves your Mac without your action.",
            symbol: "ladybug.fill", symbolTint: .orange, width: 580, height: 600
        ) {
            Button { NSWorkspace.shared.open(Self.xURL) } label: {
                HStack(spacing: 5) { XBrandIcon(size: 12); Text("@regents_sh").font(.caption.weight(.medium)) }
                    .padding(.horizontal, 9).padding(.vertical, 5)
                    .background(Color.primary.opacity(0.08), in: Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Follow Regents on X")
            .tip("Open x.com/regents_sh")
        } content: {
            Form {
                feedbackSection
                bugReportSection
            }
            .formStyle(.grouped)
        } footer: {
            Button { NSWorkspace.shared.open(Self.xURL) } label: {
                HStack(spacing: 5) { XBrandIcon(size: 12); Text("x.com/regents_sh").font(.caption) }
            }
            .buttonStyle(.plain).foregroundStyle(.secondary).accessibilityLabel("Open x.com/regents_sh")
            Spacer(minLength: 8)
            if let statusMessage {
                Text(statusMessage).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Button("Done", action: onClose).buttonStyle(.borderedProminent).keyboardShortcut(.defaultAction)
        }
        .onAppear { if screenCapture == nil { screenCapture = initialScreenCapture } }
        .sheet(isPresented: $showingDiagnostics) {
            if let app = AppDelegate.current {
                DiagnosticReportSheet(supervisor: Launch.supervisor, negotiatedCryptoSummary: app.nearMode.negotiatedCryptoSummary)
            }
        }
    }

    private var feedbackSection: some View {
        Section {
            ZStack(alignment: .topLeading) {
                TextEditor(text: $feedbackText)
                    .font(.body)
                    .frame(minHeight: 88, maxHeight: 130)
                    .scrollContentBackground(.hidden)
                    .padding(6)
                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(Color.primary.opacity(0.12), lineWidth: 1))
                if feedbackText.isEmpty {
                    Text("Share feedback, describe a bug, or suggest an improvement…")
                        .font(.body).foregroundStyle(.tertiary).padding(.horizontal, 11).padding(.vertical, 10)
                        .allowsHitTesting(false)
                }
            }

            HStack(spacing: 8) {
                Button { pickImages() } label: { Label("Attach Images…", systemImage: "photo.badge.plus") }.controlSize(.small)
                Text("\(formatBytes(totalAttachmentBytes)) / 25 MB")
                    .font(.caption.monospacedDigit()).foregroundStyle(totalAttachmentBytes > Self.maxAttachmentBytes ? .red : .secondary)
                Spacer(minLength: 4)
                Button {
                    Clipboard.copy(feedbackText.trimmingCharacters(in: .whitespacesAndNewlines))
                    copiedText = true; statusMessage = "Copied feedback text"
                    Task { try? await Task.sleep(for: .seconds(1.5)); copiedText = false }
                } label: { Label(copiedText ? "Copied" : "Copy Text", systemImage: copiedText ? "checkmark" : "doc.on.doc") }
                    .controlSize(.small).disabled(feedbackText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Button("Save Package…") { saveFeedbackPackage() }.controlSize(.small)
                    .disabled(feedbackText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && attachments.isEmpty)
                Button("Email…") { openFeedbackEmail() }.controlSize(.small)
            }

            if let attachmentError {
                Text(attachmentError).font(.caption).foregroundStyle(.orange)
            }

            if !attachments.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(attachments) { item in
                        HStack(spacing: 8) {
                            Image(nsImage: item.thumbnail).resizable().aspectRatio(contentMode: .fill)
                                .frame(width: 34, height: 24).clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).stroke(Color.primary.opacity(0.14), lineWidth: 0.5))
                            Text(item.name).font(.caption.weight(.medium)).lineLimit(1).truncationMode(.middle)
                            Text(formatBytes(item.data.count)).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                            Spacer(minLength: 4)
                            Button { attachments.removeAll { $0.id == item.id }; attachmentError = nil } label: {
                                Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                            }.buttonStyle(.plain).accessibilityLabel("Remove \(item.name)")
                        }
                    }
                }
            }
        } header: {
            Text("Feedback")
        } footer: {
            Text("Optional image attachments up to 25 MB total. Leave out keys, recovery phrases, and private chats.").font(.caption).foregroundStyle(.secondary)
        }
    }

    private var bugReportSection: some View {
        Section("Bug Report") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 10) {
                    if let shot = screenCapture {
                        Image(nsImage: shot.image).resizable().aspectRatio(contentMode: .fit)
                            .frame(width: 58, height: 38).clipShape(RoundedRectangle(cornerRadius: 5, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 5, style: .continuous).stroke(Color.primary.opacity(0.16), lineWidth: 1))
                    } else {
                        Image(systemName: "macwindow").font(.title3).foregroundStyle(.secondary).frame(width: 38, height: 38)
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Send current Cloak screen image").font(.callout.weight(.medium))
                        Text(screenCapture.map { "Captured current Cloak window (\(formatBytes($0.pngData.count)))" } ?? "Capture the active Cloak window locally as a PNG.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 4)
                }
                HStack(spacing: 8) {
                    if let shot = screenCapture {
                        Button(hasScreenAttached ? "Attached ✓" : "Attach Image") { toggleAttachScreen(shot) }
                            .buttonStyle(.borderedProminent).controlSize(.small)
                        Button(copiedScreenImage ? "Copied Image ✓" : "Copy Image") {
                            copyScreenImage(shot)
                        }.controlSize(.small)
                        Button("Save PNG…") { savePNG(shot.pngData) }.controlSize(.small)
                    } else {
                        Button("Capture Screen") {
                            if let shot = CloakWindowSnapshot.captureActiveWindow() { screenCapture = shot; attachmentError = nil; statusMessage = "Captured current Cloak screen" }
                            else { attachmentError = "No visible Cloak window to capture — open Chat, Settings, or Library behind this sheet and try again." }
                        }.controlSize(.small)
                    }
                    Spacer(minLength: 4)
                    if AppDelegate.current != nil {
                        Button("Diagnostics…") { showingDiagnostics = true }.controlSize(.small)
                    }
                }
            }
            .padding(.vertical, 2)

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Post on regents.sh/patchbay board").font(.callout.weight(.medium))
                        Text("regents.sh/patchbay/cloak").font(.caption).foregroundStyle(.secondary)
                    }
                    Button {
                        Clipboard.copy(Self.patchbayURLString)
                        copiedURL = true; statusMessage = "Copied Patchbay board URL"
                        Task { try? await Task.sleep(for: .seconds(1.5)); copiedURL = false }
                    } label: {
                        Image(systemName: copiedURL ? "checkmark" : "doc.on.doc").font(.caption)
                    }
                    .buttonStyle(.bordered).controlSize(.small)
                    .accessibilityLabel("Copy Patchbay board URL").tip("Copy https://regents.sh/patchbay/cloak")

                    Spacer(minLength: 4)

                    Button {
                        Clipboard.copy(agentPrompt)
                        copiedAgentPrompt = true; statusMessage = "Copied agent prompt for Patchbay"
                        Task { try? await Task.sleep(for: .seconds(1.5)); copiedAgentPrompt = false }
                    } label: {
                        Label(copiedAgentPrompt ? "Copied" : "Agent copy", systemImage: copiedAgentPrompt ? "checkmark" : "doc.on.doc")
                    }
                    .controlSize(.small).tip("Copy a prompt for your AI agent to post this on Patchbay")

                    Button("Open Board…") { NSWorkspace.shared.open(Self.patchbayURL) }
                        .buttonStyle(.borderedProminent).controlSize(.small)
                }
            }
            .padding(.vertical, 2)
        }
    }

    private func toggleAttachScreen(_ shot: (image: NSImage, pngData: Data)) {
        if hasScreenAttached {
            attachments.removeAll(where: \.isCurrentScreen)
            attachmentError = nil
            return
        }
        guard totalAttachmentBytes + shot.pngData.count <= Self.maxAttachmentBytes else {
            attachmentError = "Adding the screen image would exceed the 25 MB attachment limit."
            return
        }
        attachments.insert(FeedbackImageAttachment(name: "cloak-\(Self.release)-screen.png", data: shot.pngData, thumbnail: shot.image, isCurrentScreen: true), at: 0)
        attachmentError = nil
        statusMessage = "Attached current Cloak screen image"
    }

    private func copyScreenImage(_ shot: (image: NSImage, pngData: Data)) {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setData(shot.pngData, forType: .png)
        pb.writeObjects([shot.image])
        copiedScreenImage = true; statusMessage = "Copied screen image — paste with ⌘V"
        Task { try? await Task.sleep(for: .seconds(1.5)); copiedScreenImage = false }
    }

    private func pickImages() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = [.png, .jpeg, .heic, .webP, .gif]
        panel.message = "Choose up to 25 MB of images to attach to your feedback."
        guard panel.runModal() == .OK else { return }
        attachmentError = nil
        var running = totalAttachmentBytes
        for url in panel.urls {
            guard let data = try? Data(contentsOf: url), let img = NSImage(data: data) else {
                attachmentError = "Couldn't read image \(url.lastPathComponent)."
                continue
            }
            guard running + data.count <= Self.maxAttachmentBytes else {
                attachmentError = "Skipped \(url.lastPathComponent): total image attachments cannot exceed 25 MB."
                break
            }
            running += data.count
            attachments.append(FeedbackImageAttachment(name: url.lastPathComponent, data: data, thumbnail: img))
        }
    }

    private func savePNG(_ data: Data) {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "cloak-\(Self.release)-screen.png"
        panel.allowedContentTypes = [.png]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            try data.write(to: url, options: .atomic)
            statusMessage = "Saved \(url.lastPathComponent)"
        } catch { attachmentError = error.localizedDescription }
    }

    private func saveFeedbackPackage() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false; panel.canChooseDirectories = true; panel.canCreateDirectories = true
        panel.prompt = "Save Here"
        guard panel.runModal() == .OK, let dir = panel.url else { return }
        let stamp = ISO8601DateFormatter().string(from: .now).replacingOccurrences(of: ":", with: "-")
        let folder = dir.appending(path: "Cloak-\(Self.release)-Feedback-\(stamp)")
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let body = "Cloak \(Self.release)\n\n\(feedbackText.trimmingCharacters(in: .whitespacesAndNewlines))\n"
            try Data(body.utf8).write(to: folder.appending(path: "feedback.txt"), options: .atomic)
            for (idx, item) in attachments.enumerated() {
                let safe = item.name.replacingOccurrences(of: "/", with: "_")
                try item.data.write(to: folder.appending(path: "\(idx + 1)-\(safe)"), options: .atomic)
            }
            NSWorkspace.shared.activateFileViewerSelecting([folder])
            statusMessage = "Saved feedback package"
        } catch { attachmentError = error.localizedDescription }
    }

    private func openFeedbackEmail() {
        let subject = "Cloak \(Self.release) Feedback"
        let body = feedbackText.trimmingCharacters(in: .whitespacesAndNewlines)
        var comps = URLComponents()
        comps.scheme = "mailto"; comps.path = Self.email
        comps.queryItems = [URLQueryItem(name: "subject", value: subject)] + (body.isEmpty ? [] : [URLQueryItem(name: "body", value: body)])
        if let url = comps.url, NSWorkspace.shared.open(url) {
            statusMessage = "Opened Mail composer"
        } else {
            attachmentError = "Couldn't open a Mail app — use Copy Text or Save Package and email \(Self.email)."
        }
    }

    private func formatBytes(_ bytes: Int) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
    }
}
