import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import SwiftUI
import UniformTypeIdentifiers

struct FeedbackImageAttachment: Identifiable {
    let id = UUID(); let name: String; let data: Data; let thumbnail: NSImage
    var isCurrentScreen: Bool = false
}

@MainActor
enum CloakWindowSnapshot {
    static func captureActiveWindow() -> (image: NSImage, pngData: Data)? {
        guard let window = NSApp.keyWindow ?? NSApp.mainWindow ?? NSApp.windows.first(where: { $0.isVisible && !($0 is NSPanel) }),
              let view = window.contentView, view.bounds.width > 1, view.bounds.height > 1,
              let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return nil }
        view.cacheDisplay(in: view.bounds, to: rep)
        guard let png = rep.representation(using: .png, properties: [:]) else { return nil }
        let img = NSImage(size: view.bounds.size); img.addRepresentation(rep)
        return (img, png)
    }
}

struct XBrandIcon: View {
    var size: CGFloat = 14
    var body: some View {
        Canvas { ctx, sz in
            let w = sz.width, h = sz.height
            let pts: [(CGFloat, CGFloat)] = [(0.76,0.08),(0.91,0.08),(0.58,0.45),(0.96,0.92),(0.66,0.92),(0.43,0.62),(0.16,0.92),(0.01,0.92),(0.36,0.52),(0,0.08),(0.31,0.08),(0.52,0.35)]
            var p = Path(); p.move(to: CGPoint(x: w * pts[0].0, y: h * pts[0].1))
            for pt in pts.dropFirst() { p.addLine(to: CGPoint(x: w * pt.0, y: h * pt.1)) }
            p.closeSubpath(); ctx.fill(p, with: .foreground)
        }
        .frame(width: size, height: size).accessibilityHidden(true)
    }
}

private struct BugReportCornerOverlay: ViewModifier {
    @State private var showingSheet = false
    @State private var capturedScreen: (image: NSImage, pngData: Data)?
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottomTrailing) {
                Button { capturedScreen = CloakWindowSnapshot.captureActiveWindow(); showingSheet = true } label: {
                    Image(systemName: "ladybug.fill").font(.system(size: 13, weight: .medium))
                        .foregroundStyle(hovering ? Color.primary : Color.secondary)
                        .frame(width: 30, height: 30).background(.ultraThinMaterial, in: Circle())
                        .overlay(Circle().stroke(Color.primary.opacity(hovering ? 0.28 : 0.12), lineWidth: 1))
                        .shadow(color: .black.opacity(hovering ? 0.22 : 0.14), radius: hovering ? 6 : 4, y: 2)
                        .animation(reduceMotion ? nil : .hover, value: hovering)
                }
                .buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0)).onHover { hovering = $0 }
                .accessibilityLabel("Feedback & Bug Report").tip("Feedback & Bug Report")
                .padding(.trailing, 14).padding(.bottom, 14)
            }
            .sheet(isPresented: $showingSheet) { FeedbackBugReportSheet(initialScreenCapture: capturedScreen, onClose: { showingSheet = false }) }
    }
}

extension View { func bugReportCornerButton() -> some View { modifier(BugReportCornerOverlay()) } }

struct FeedbackBugReportSheet: View {
    static let maxAttachmentBytes = 25 * 1024 * 1024
    static let release = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.9.0"
    static let patchbayURLString = "https://regents.sh/patchbay/cloak"
    static let patchbayURL = URL(string: patchbayURLString)!, xURL = URL(string: "https://x.com/regents_sh")!, email = "build@regents.sh"

    let initialScreenCapture: (image: NSImage, pngData: Data)?
    let onClose: () -> Void

    @State private var feedbackText = ""
    @State private var attachments: [FeedbackImageAttachment] = []
    @State private var screenCapture: (image: NSImage, pngData: Data)?
    @State private var attachmentError: String?
    @State private var statusMessage: String?
    @State private var sendingTarget: String?
    @State private var sendError: String?
    @State private var detectedSecretKinds: [String] = []
    @State private var sentReceipt: FeedbackSubmissionReceipt?
    @State private var screenshotSentReceipt: FeedbackSubmissionReceipt?
    @State private var copiedKey: String?
    @State private var showingDiagnostics = false

    private var totalAttachmentBytes: Int { attachments.reduce(0) { $0 + $1.data.count } }
    private var hasScreenAttached: Bool { attachments.contains(where: \.isCurrentScreen) }
    private var isSendingAny: Bool { sendingTarget != nil }
    private var trimmedFeedback: String { feedbackText.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var agentPrompt: String {
        let extra = trimmedFeedback.isEmpty ? "Ask me what I was doing, what happened and what I expected, and post exactly that." : "Include this feedback: \"\(trimmedFeedback)\"."
        return "Post my feedback about the Regents Cloak Mac app, version \(Self.release), on Patchbay at \(Self.patchbayURLString). \(extra) Leave out keys, passwords, wallet addresses and what my chats said."
    }

    var body: some View {
        ActionSheetChrome(title: "Feedback & Bug Report", subtitle: "Cloak \(Self.release) · Nothing leaves your Mac without your action.", symbol: "ladybug.fill", symbolTint: .orange, width: 650, height: 600) {
            Button { NSWorkspace.shared.open(Self.xURL) } label: {
                HStack(spacing: 5) { XBrandIcon(size: 12); Text("@regents_sh").font(.caption.weight(.medium)) }
                    .padding(.horizontal, 9).padding(.vertical, 5).background(Color.primary.opacity(0.08), in: Capsule())
            }
            .buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08)).accessibilityLabel("Follow Regents on X").tip("Open x.com/regents_sh")
        } content: {
            Form { feedbackSection; bugReportSection }.formStyle(.grouped)
        } footer: {
            Button { NSWorkspace.shared.open(Self.xURL) } label: { HStack(spacing: 5) { XBrandIcon(size: 12); Text("x.com/regents_sh").font(.caption) }.padding(.horizontal, 6).padding(.vertical, 3) }
                .buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08)).foregroundStyle(.secondary).accessibilityLabel("Open x.com/regents_sh")
            Spacer(minLength: 8)
            if let statusMessage { Text(statusMessage).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
            Button("Done", action: onClose).buttonStyle(.cloakProminent).keyboardShortcut(.defaultAction)
        }
        .onAppear { if screenCapture == nil { screenCapture = initialScreenCapture } }
        .modalEditingGuard(isSendingAny || !trimmedFeedback.isEmpty || !attachments.isEmpty)
        .sheet(isPresented: $showingDiagnostics) {
            if let app = AppDelegate.current { DiagnosticReportSheet(supervisor: Launch.supervisor, negotiatedCryptoSummary: app.nearMode.negotiatedCryptoSummary) }
        }
    }

    private var feedbackSection: some View {
        Section {
            ZStack(alignment: .topLeading) {
                TextEditor(text: $feedbackText).font(.body).frame(minHeight: 88, maxHeight: 130).scrollContentBackground(.hidden).padding(6)
                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(Color.primary.opacity(0.12), lineWidth: 1))
                if feedbackText.isEmpty {
                    Text("Share feedback, describe a bug, or suggest an improvement…").font(.body).foregroundStyle(.tertiary).padding(.horizontal, 11).padding(.vertical, 10).allowsHitTesting(false)
                }
            }
            HStack(spacing: 6) {
                Button { pickImages() } label: { Label("Attach…", systemImage: "photo.badge.plus").fixedSize() }.controlSize(.small)
                Text("\(formatBytes(totalAttachmentBytes)) / 10 MB").font(.caption.monospacedDigit()).fixedSize()
                    .foregroundStyle(totalAttachmentBytes > FeedbackSubmitter.maxTotalImageBytes || attachments.count > FeedbackSubmitter.maxDirectImages ? .red : .secondary)
                Spacer(minLength: 4)
                Button {
                    Clipboard.copy(trimmedFeedback); markCopied("text", "Copied feedback text")
                } label: { Label(copiedKey == "text" ? "Copied" : "Copy Text", systemImage: copiedKey == "text" ? "checkmark" : "doc.on.doc").fixedSize() }
                    .controlSize(.small).disabled(trimmedFeedback.isEmpty)
                Button("Save Package…") { saveFeedbackPackage() }.controlSize(.small).fixedSize().disabled(trimmedFeedback.isEmpty && attachments.isEmpty)
                Button("Email…") { openFeedbackEmail() }.controlSize(.small).fixedSize()
                Button { Task { await submitFeedback(forScreen: nil) } } label: {
                    if sendingTarget == "feedback" { HStack(spacing: 5) { ProgressView().controlSize(.mini); Text("Sending…") } }
                    else { Label("Send", systemImage: "paperplane.fill").fixedSize() }
                }
                .buttonStyle(.cloakProminent).controlSize(.small)
                .disabled(isSendingAny || (trimmedFeedback.isEmpty && attachments.isEmpty)).accessibilityLabel("Send feedback to Regents")
            }
            if let sendError {
                HStack(alignment: .center, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange).font(.caption)
                    Text(sendError).font(.caption).foregroundStyle(.orange)
                    Spacer(minLength: 4)
                    if !detectedSecretKinds.isEmpty { Button("Scrub Secrets") { scrubFeedbackSecrets() }.controlSize(.mini) }
                }
            }
            if let receipt = sentReceipt {
                Label("Sent to Regents (\(receipt.id))\(receipt.secretsRedacted ? " · secrets redacted" : "").", systemImage: "checkmark.circle.fill")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let attachmentError { Text(attachmentError).font(.caption).foregroundStyle(.orange) }
            if !attachments.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(attachments) { item in
                        HStack(spacing: 8) {
                            Image(nsImage: item.thumbnail).resizable().aspectRatio(contentMode: .fill).frame(width: 34, height: 24)
                                .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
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
        } header: { Text("Feedback") } footer: {
            Text("Direct Send supports up to 4 images (4 MB each, 10 MB total) with EXIF metadata stripped before upload. Leave out keys, recovery phrases, and private chats.").font(.caption).foregroundStyle(.secondary)
        }
    }

    private var bugReportSection: some View {
        Section("Bug Report") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 10) {
                    if let shot = screenCapture {
                        Image(nsImage: shot.image).resizable().aspectRatio(contentMode: .fit).frame(width: 58, height: 38)
                            .clipShape(RoundedRectangle(cornerRadius: 5, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 5, style: .continuous).stroke(Color.primary.opacity(0.16), lineWidth: 1))
                    } else { Image(systemName: "macwindow").font(.title3).foregroundStyle(.secondary).frame(width: 38, height: 38) }
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Send current Cloak screen image").font(.callout.weight(.medium))
                        Text(screenCapture.map { "Captured current Cloak window (\(formatBytes($0.pngData.count)))" } ?? "Capture the active Cloak window locally as a PNG.").font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 4)
                }
                HStack(spacing: 8) {
                    if let shot = screenCapture {
                        Button { Task { await submitFeedback(forScreen: shot) } } label: {
                            if sendingTarget == "screen" { HStack(spacing: 5) { ProgressView().controlSize(.mini); Text("Sending…") } }
                            else { Label("Send", systemImage: "paperplane.fill") }
                        }
                        .buttonStyle(.cloakProminent).controlSize(.small).disabled(isSendingAny).accessibilityLabel("Send current Cloak screen image")
                        Button(hasScreenAttached ? "Attached ✓" : "Attach Image") { toggleAttachScreen(shot) }.controlSize(.small)
                        Button(copiedKey == "screen" ? "Copied Image ✓" : "Copy Image") { copyScreenImage(shot) }.controlSize(.small)
                        Button("Save PNG…") { savePNG(shot.pngData) }.controlSize(.small)
                    } else {
                        Button("Capture Screen") {
                            if let shot = CloakWindowSnapshot.captureActiveWindow() { screenCapture = shot; attachmentError = nil; statusMessage = "Captured current Cloak screen" }
                            else { attachmentError = "No visible Cloak window to capture — open Chat, Settings, or Library behind this sheet and try again." }
                        }.controlSize(.small)
                    }
                    Spacer(minLength: 4)
                    if AppDelegate.current != nil { Button("Diagnostics…") { showingDiagnostics = true }.controlSize(.small) }
                }
                if let shotReceipt = screenshotSentReceipt {
                    Label("Sent screen image (\(shotReceipt.id)).", systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(.secondary)
                }
            }.padding(.vertical, 2)

            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Post on regents.sh/patchbay board").font(.callout.weight(.medium))
                    Text("regents.sh/patchbay/cloak").font(.caption).foregroundStyle(.secondary)
                }
                Button {
                    Clipboard.copy(Self.patchbayURLString); markCopied("url", "Copied Patchbay board URL")
                } label: { Image(systemName: copiedKey == "url" ? "checkmark" : "doc.on.doc").font(.caption) }
                    .buttonStyle(.cloakPush).controlSize(.small).accessibilityLabel("Copy Patchbay board URL").tip("Copy https://regents.sh/patchbay/cloak")
                Spacer(minLength: 4)
                Button {
                    Clipboard.copy(agentPrompt); markCopied("agent", "Copied agent prompt for Patchbay")
                } label: { Label(copiedKey == "agent" ? "Copied" : "Agent copy", systemImage: copiedKey == "agent" ? "checkmark" : "doc.on.doc") }
                    .controlSize(.small).tip("Copy a prompt for your AI agent to post this on Patchbay")
                Button("Open Board…") { NSWorkspace.shared.open(Self.patchbayURL) }.buttonStyle(.cloakProminent).controlSize(.small)
            }.padding(.vertical, 2)
        }
    }

    private func toggleAttachScreen(_ shot: (image: NSImage, pngData: Data)) {
        if hasScreenAttached { attachments.removeAll(where: \.isCurrentScreen); attachmentError = nil; return }
        guard totalAttachmentBytes + shot.pngData.count <= Self.maxAttachmentBytes else { attachmentError = "Adding the screen image would exceed the 25 MB attachment limit."; return }
        attachments.insert(FeedbackImageAttachment(name: "cloak-\(Self.release)-screen.png", data: shot.pngData, thumbnail: shot.image, isCurrentScreen: true), at: 0)
        attachmentError = nil; statusMessage = "Attached current Cloak screen image"
    }

    private func markCopied(_ key: String, _ msg: String) {
        copiedKey = key; statusMessage = msg
        Task { try? await Task.sleep(for: .seconds(1.5)); if copiedKey == key { copiedKey = nil } }
    }

    private func copyScreenImage(_ shot: (image: NSImage, pngData: Data)) {
        let pb = NSPasteboard.general; pb.clearContents(); pb.setData(shot.pngData, forType: .png); pb.writeObjects([shot.image])
        markCopied("screen", "Copied screen image — paste with ⌘V")
    }

    private func pickImages() {
        let panel = NSOpenPanel(); panel.allowsMultipleSelection = true; panel.canChooseDirectories = false
        panel.allowedContentTypes = [.png, .jpeg, .heic, .webP, .gif]; panel.message = "Choose up to 25 MB of images to attach to your feedback."
        guard panel.runModal() == .OK else { return }
        attachmentError = nil; var running = totalAttachmentBytes
        for url in panel.urls {
            guard let data = try? Data(contentsOf: url), let img = NSImage(data: data) else { attachmentError = "Couldn't read image \(url.lastPathComponent)."; continue }
            guard running + data.count <= Self.maxAttachmentBytes else { attachmentError = "Skipped \(url.lastPathComponent): total image attachments cannot exceed 25 MB."; break }
            running += data.count; attachments.append(FeedbackImageAttachment(name: url.lastPathComponent, data: data, thumbnail: img))
        }
    }

    private func savePNG(_ data: Data) {
        let panel = NSSavePanel(); panel.nameFieldStringValue = "cloak-\(Self.release)-screen.png"; panel.allowedContentTypes = [.png]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do { try data.write(to: url, options: .atomic); statusMessage = "Saved \(url.lastPathComponent)" } catch { attachmentError = error.localizedDescription }
    }

    private func saveFeedbackPackage() {
        let panel = NSOpenPanel(); panel.canChooseFiles = false; panel.canChooseDirectories = true; panel.canCreateDirectories = true; panel.prompt = "Save Here"
        guard panel.runModal() == .OK, let dir = panel.url else { return }
        let stamp = ISO8601DateFormatter().string(from: .now).replacingOccurrences(of: ":", with: "-")
        let folder = dir.appending(path: "Cloak-\(Self.release)-Feedback-\(stamp)")
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try Data("Cloak \(Self.release)\n\n\(trimmedFeedback)\n".utf8).write(to: folder.appending(path: "feedback.txt"), options: .atomic)
            for (idx, item) in attachments.enumerated() {
                try item.data.write(to: folder.appending(path: "\(idx + 1)-\(item.name.replacingOccurrences(of: "/", with: "_"))"), options: .atomic)
            }
            NSWorkspace.shared.activateFileViewerSelecting([folder]); statusMessage = "Saved feedback package"
        } catch { attachmentError = error.localizedDescription }
    }

    private func openFeedbackEmail() {
        var comps = URLComponents(); comps.scheme = "mailto"; comps.path = Self.email
        comps.queryItems = [URLQueryItem(name: "subject", value: "Cloak \(Self.release) Feedback")] + (trimmedFeedback.isEmpty ? [] : [URLQueryItem(name: "body", value: trimmedFeedback)])
        if let url = comps.url, NSWorkspace.shared.open(url) { statusMessage = "Opened Mail composer" }
        else { attachmentError = "Couldn't open a Mail app — use Copy Text or Save Package and email \(Self.email)." }
    }

    private func submitFeedback(forScreen shot: (image: NSImage, pngData: Data)?) async {
        sendError = nil; detectedSecretKinds = []
        if shot != nil { screenshotSentReceipt = nil } else { sentReceipt = nil }
        sendingTarget = shot != nil ? "screen" : "feedback"; defer { sendingTarget = nil }
        var payloads: [FeedbackAttachmentPayload] = shot.map { [FeedbackAttachmentPayload(filename: "cloak-\(Self.release)-screen.png", data: $0.pngData, isCurrentScreen: true)] } ?? []
        for item in attachments where shot == nil || !item.isCurrentScreen {
            if payloads.count >= FeedbackSubmitter.maxDirectImages { break }
            payloads.append(FeedbackAttachmentPayload(filename: item.name, data: item.data, isCurrentScreen: item.isCurrentScreen))
        }
        let kind: FeedbackKind = shot != nil ? (trimmedFeedback.isEmpty ? .screenshot : .bugReport) : (hasScreenAttached ? .bugReport : .feedback)
        let title = (NSApp.keyWindow ?? NSApp.mainWindow)?.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let req = FeedbackSubmissionRequest(kind: kind, message: feedbackText, appVersion: Self.release, activeView: (title?.isEmpty == false) ? title : "Regents Cloak", attachments: payloads)
        do {
            let receipt = try await FeedbackSubmitter.submit(req, securityProfile: AppSettings.standard.securityProfile)
            if shot != nil { screenshotSentReceipt = receipt } else { sentReceipt = receipt }
            if shot == nil || !trimmedFeedback.isEmpty { feedbackText = ""; attachments = []; attachmentError = nil }
            statusMessage = "\(shot != nil ? "Screen image" : "Feedback") sent (\(receipt.id))"
        } catch {
            if case .secretsDetected(let kinds) = error { detectedSecretKinds = kinds }
            sendError = error.localizedDescription; statusMessage = "\(shot != nil ? "Screen image" : "Feedback") not sent"
        }
    }

    private func scrubFeedbackSecrets() {
        let (scrubbed, count) = PrivacyShield.scrubSecrets(in: feedbackText)
        feedbackText = scrubbed; detectedSecretKinds = []; sendError = nil
        statusMessage = count > 0 ? "Scrubbed \(count) secret(s) — review and press Send" : "No secrets found"
    }

    private func formatBytes(_ bytes: Int) -> String { ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file) }
}
