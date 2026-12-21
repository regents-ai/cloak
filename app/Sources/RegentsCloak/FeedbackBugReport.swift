import AppKit
import CloakChat
import CloakControl
import CloakDoor
import CloakSupervisor
import Observation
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

@MainActor @Observable
final class FeedbackNotificationCenter {
    static let shared = FeedbackNotificationCenter()
    private static let storageKey = "cloak.feedback.tracked.v1"
    private static let minPollInterval: TimeInterval = 180

    private(set) var records: [FeedbackAckRecord] = []
    private(set) var isChecking = false
    @ObservationIgnored private var lastCheckedAt: Date?
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var activeRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var profileObserver: (any NSObjectProtocol)?

    private init() {
        records = loadRecords()
        profileObserver = NotificationCenter.default.addObserver(
            forName: .cloakSecurityProfileChanged,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                if AppSettings.standard.effectiveSecurityProfile != .privateCloud {
                    self?.cancelInFlight()
                }
            }
        }
    }

    func visibleNotifications(for profile: SecurityProfile) -> [FeedbackAckRecord] {
        FeedbackAckLedger.visibleNotifications(in: records, securityProfile: profile)
    }

    func recordSubmission(receipt: FeedbackSubmissionReceipt, kind: FeedbackKind, preview: String) {
        records = FeedbackAckLedger.recordSubmission(
            records: records,
            receipt: receipt,
            kind: kind,
            preview: preview
        )
        saveRecords()
    }

    func dismiss(id: String) {
        records = FeedbackAckLedger.dismiss(id: id, in: records)
        saveRecords()
    }

    func cancelInFlight() {
        generation &+= 1
        activeRefreshTask?.cancel()
        activeRefreshTask = nil
        isChecking = false
        lastCheckedAt = nil
    }

    func refreshIfAllowed(profile: SecurityProfile, force: Bool = false) async {
        guard profile == .privateCloud else {
            cancelInFlight()
            return
        }
        let items = FeedbackAckLedger.queryItems(
            from: records,
            securityProfile: profile,
            includeDismissed: force
        )
        guard !items.isEmpty else {
            return
        }
        if !force, let last = lastCheckedAt, Date().timeIntervalSince(last) < Self.minPollInterval {
            return
        }
        guard !isChecking else {
            return
        }
        generation &+= 1
        let gen = generation
        isChecking = true
        let task = Task { @MainActor [weak self] in
            guard let self else {
                return
            }
            defer {
                if self.generation == gen {
                    self.isChecking = false
                    self.activeRefreshTask = nil
                }
            }
            do {
                let updates = try await FeedbackSubmitter.checkStatuses(
                    items,
                    securityProfile: profile,
                    appVersion: FeedbackBugReportSheet.release
                )
                guard !Task.isCancelled,
                      self.generation == gen,
                      AppSettings.standard.effectiveSecurityProfile == .privateCloud
                else {
                    return
                }
                self.lastCheckedAt = Date()
                let next = FeedbackAckLedger.apply(updates: updates, to: self.records)
                if next != self.records {
                    self.records = next
                    self.saveRecords()
                }
            } catch {
                if !Task.isCancelled, self.generation == gen {
                    self.lastCheckedAt = Date()
                }
            }
        }
        activeRefreshTask = task
        await withTaskCancellationHandler {
            await task.value
        } onCancel: {
            task.cancel()
        }
    }

    private func loadRecords() -> [FeedbackAckRecord] {
        guard let data = UserDefaults.standard.data(forKey: Self.storageKey),
              let decoded = try? JSONDecoder().decode([FeedbackAckRecord].self, from: data)
        else {
            return []
        }
        return FeedbackAckLedger.prune(decoded)
    }

    private func saveRecords() {
        guard let data = try? JSONEncoder().encode(records) else {
            return
        }
        UserDefaults.standard.set(data, forKey: Self.storageKey)
    }
}

@MainActor @Observable
final class FeedbackBugReportRouter {
    static let shared = FeedbackBugReportRouter()

    struct Request: Identifiable, Equatable {
        let id = UUID()
        let prefillText: String
    }

    private(set) var pendingRequest: Request?

    func openBugReport(prefillText: String) {
        pendingRequest = Request(prefillText: prefillText)
        AppDelegate.current?.showMainWindow()
    }

    func consumePendingRequest() -> Request? {
        defer { pendingRequest = nil }
        return pendingRequest
    }
}

private struct BugReportCornerOverlay: ViewModifier {
    @State private var showingSheet = false
    @State private var sheetSessionID = UUID()
    @State private var initialFeedbackText = ""
    @State private var capturedScreen: (image: NSImage, pngData: Data)?
    @State private var hovering = false
    @State private var confirmExternalURL: URL?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var settings: AppSettings { AppSettings.standard }
    private var notifications: FeedbackNotificationCenter { FeedbackNotificationCenter.shared }
    private var router: FeedbackBugReportRouter { FeedbackBugReportRouter.shared }

    func body(content: Content) -> some View {
        let profile = settings.effectiveSecurityProfile
        let visibleAcks = notifications.visibleNotifications(for: profile)

        content
            .overlay(alignment: .bottomTrailing) {
                VStack(alignment: .trailing, spacing: 8) {
                    if let latest = visibleAcks.first {
                        feedbackAckBanner(for: latest, extraCount: max(0, visibleAcks.count - 1))
                            .transition(.move(edge: .trailing).combined(with: .opacity))
                    }
                    Button {
                        capturedScreen = CloakWindowSnapshot.captureActiveWindow()
                        initialFeedbackText = ""
                        sheetSessionID = UUID()
                        showingSheet = true
                    } label: {
                        Image(systemName: "ladybug.fill")
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(hovering ? Color.primary : Color.secondary)
                            .frame(width: 30, height: 30)
                            .background(.ultraThinMaterial, in: Circle())
                            .overlay(Circle().stroke(Color.primary.opacity(hovering ? 0.28 : 0.12), lineWidth: 1))
                            .overlay(alignment: .topTrailing) {
                                if !visibleAcks.isEmpty {
                                    Circle()
                                        .fill(Color.green)
                                        .frame(width: 8, height: 8)
                                        .overlay(Circle().stroke(Color(nsColor: .windowBackgroundColor), lineWidth: 1.5))
                                        .offset(x: 1, y: -1)
                                }
                            }
                            .shadow(color: .black.opacity(hovering ? 0.22 : 0.14), radius: hovering ? 6 : 4, y: 2)
                            .animation(reduceMotion ? nil : .hover, value: hovering)
                    }
                    .buttonStyle(.tactile(Circle(), pressScale: 0.92, hoverOpacity: 0))
                    .onHover { hovering = $0 }
                    .accessibilityLabel("Feedback & Bug Report")
                    .tip("Feedback & Bug Report")
                }
                .padding(.leading, 14)
                .padding(.trailing, 14)
                .padding(.bottom, 14)
            }
            .task(id: profile) {
                guard profile == .privateCloud else {
                    notifications.cancelInFlight()
                    return
                }
                while !Task.isCancelled {
                    await notifications.refreshIfAllowed(profile: profile)
                    do {
                        try await Task.sleep(for: .seconds(600))
                    } catch {
                        break
                    }
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                Task {
                    await notifications.refreshIfAllowed(profile: settings.effectiveSecurityProfile)
                }
            }
            .onAppear {
                consumePendingBugReport()
            }
            .onChange(of: router.pendingRequest?.id) { _, _ in
                consumePendingBugReport()
            }
            .sheet(isPresented: $showingSheet) {
                FeedbackBugReportSheet(
                    initialScreenCapture: capturedScreen,
                    initialFeedbackText: initialFeedbackText,
                    onClose: {
                        showingSheet = false
                        initialFeedbackText = ""
                    }
                )
                .id(sheetSessionID)
            }
            .cloakExternalBrowserSheet($confirmExternalURL)
    }

    private func consumePendingBugReport() {
        guard let request = router.consumePendingRequest() else { return }
        capturedScreen = CloakWindowSnapshot.captureActiveWindow()
        initialFeedbackText = request.prefillText
        sheetSessionID = request.id
        showingSheet = true
    }

    private func feedbackAckBanner(for record: FeedbackAckRecord, extraCount: Int) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "checkmark.seal.fill")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(.green)
                    .padding(.top, 1)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(extraCount > 0 ? "Regents acknowledged your feedback (+\(extraCount) more)" : "Regents acknowledged your feedback")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.primary)
                        .fixedSize(horizontal: false, vertical: true)
                    if let note = record.acknowledgmentNote, !note.isEmpty {
                        Text(note)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(4)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    } else {
                        Text("Thank you for sending report \(record.id).")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 4)
                Button {
                    notifications.dismiss(id: record.id)
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.secondary)
                        .frame(width: 20, height: 20)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Dismiss feedback acknowledgement")
            }
            AdaptiveSplitRow(spacing: 6, verticalSpacing: 4, minSpacer: 4, trailingWrap: .flow) {
                HStack(spacing: 6) {
                    if let url = record.validatedPatchbayURL {
                        Button {
                            confirmExternalURL = url
                        } label: {
                            Label("View on Patchbay", systemImage: "arrow.up.right")
                                .font(.caption2.weight(.medium))
                                .fixedSize()
                        }
                        .buttonStyle(.cloakPush)
                        .controlSize(.mini)
                    }
                    Button("Details") {
                        capturedScreen = CloakWindowSnapshot.captureActiveWindow()
                        initialFeedbackText = ""
                        sheetSessionID = UUID()
                        showingSheet = true
                    }
                    .controlSize(.mini)
                    .fixedSize()
                }
            } trailing: {
                Text(record.id)
                    .font(.caption2.monospaced())
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
        .padding(10)
        .frame(maxWidth: 300, alignment: .leading)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(Color.primary.opacity(0.14), lineWidth: 1)
        )
        .shadow(color: .black.opacity(0.22), radius: 10, y: 4)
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

    @State private var feedbackText: String

    init(
        initialScreenCapture: (image: NSImage, pngData: Data)?,
        initialFeedbackText: String = "",
        onClose: @escaping () -> Void
    ) {
        self.initialScreenCapture = initialScreenCapture
        self.onClose = onClose
        _feedbackText = State(initialValue: initialFeedbackText)
    }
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
    @State private var confirmExternalURL: URL?

    private var totalAttachmentBytes: Int { attachments.reduce(0) { $0 + $1.data.count } }
    private var hasScreenAttached: Bool { attachments.contains(where: \.isCurrentScreen) }
    private var isSendingAny: Bool { sendingTarget != nil }
    private var trimmedFeedback: String { feedbackText.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var exceedsDirectSendLimit: Bool { overLimit(imagesForSend()) }
    private var exceedsScreenLimit: Bool { overLimit(imagesForSend(screen: screenCapture?.pngData)) }

    private func imagesForSend(screen: Data? = nil) -> [FeedbackAttachmentPayload] {
        var images = screen.map { [FeedbackAttachmentPayload(filename: "cloak-\(Self.release)-screen.png", data: $0, isCurrentScreen: true)] } ?? []
        for item in attachments where screen == nil || !item.isCurrentScreen {
            images.append(FeedbackAttachmentPayload(filename: item.name, data: item.data, isCurrentScreen: item.isCurrentScreen))
        }
        return images
    }

    private func overLimit(_ images: [FeedbackAttachmentPayload]) -> Bool {
        images.count > FeedbackSubmitter.maxDirectImages || images.reduce(0) { $0 + $1.data.count } > FeedbackSubmitter.maxTotalImageBytes
    }

    private var agentPrompt: String {
        let extra = trimmedFeedback.isEmpty ? "Ask me what I was doing, what happened and what I expected, and post exactly that." : "Include this feedback: \"\(trimmedFeedback)\"."
        return "Post my feedback about the Regents Cloak Mac app, version \(Self.release), on Patchbay at \(Self.patchbayURLString). \(extra) Leave out keys, passwords, wallet addresses and what my chats said."
    }

    var body: some View {
        ActionSheetChrome(
            title: "Feedback & Bug Report",
            subtitle: "Cloak \(Self.release) · Drafts stay local; All modes checks Sentinel for sent report updates.",
            symbol: "ladybug.fill",
            symbolTint: .orange,
            width: 650,
            height: 600,
            onDismissRequest: onClose
        ) {
            Button { confirmExternalURL = Self.xURL } label: {
                HStack(spacing: 5) { XBrandIcon(size: 12); Text("@regents_sh").font(.caption.weight(.medium)) }
                    .padding(.horizontal, 9).padding(.vertical, 5).background(Color.primary.opacity(0.08), in: Capsule())
            }
            .buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08)).fixedSize().accessibilityLabel("Follow Regents on X").tip("Open x.com/regents_sh")
        } content: {
            Form {
                feedbackSection
                recentSubmissionsSection
                bugReportSection
            }
            .formStyle(.grouped)
        } footer: {
            Button { confirmExternalURL = Self.xURL } label: { HStack(spacing: 5) { XBrandIcon(size: 12); Text("x.com/regents_sh").font(.caption) }.padding(.horizontal, 6).padding(.vertical, 3) }
                .buttonStyle(.tactile(Capsule(), pressScale: 0.96, hoverOpacity: 0.08)).foregroundStyle(.secondary).fixedSize().accessibilityLabel("Open x.com/regents_sh")
            Spacer(minLength: 8)
            if let statusMessage {
                Text(statusMessage).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail).help(statusMessage)
            }
            Button("Done", action: onClose).buttonStyle(.cloakProminent).keyboardShortcut(.cancelAction).fixedSize().layoutPriority(1)
        }
        .onAppear {
            if screenCapture == nil {
                screenCapture = initialScreenCapture
            }
        }
        .task {
            await FeedbackNotificationCenter.shared.refreshIfAllowed(
                profile: AppSettings.standard.effectiveSecurityProfile
            )
        }
        .onChange(of: AppSettings.standard.effectiveSecurityProfile) { _, next in
            if next != .privateCloud {
                FeedbackNotificationCenter.shared.cancelInFlight()
            }
        }
        .modalEditingGuard(isSendingAny || !trimmedFeedback.isEmpty || !attachments.isEmpty)
        .sheet(isPresented: $showingDiagnostics) {
            if let app = AppDelegate.current { DiagnosticReportSheet(supervisor: Launch.supervisor, negotiatedCryptoSummary: app.nearMode.negotiatedCryptoSummary) }
        }
        .cloakExternalBrowserSheet($confirmExternalURL)
    }

    private var feedbackSection: some View {
        Section {
            ZStack(alignment: .topLeading) {
                TextEditor(text: $feedbackText).font(.body).frame(minHeight: 88, maxHeight: 130).scrollContentBackground(.hidden).padding(6)
                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(Color.primary.opacity(0.12), lineWidth: 1))
                if feedbackText.isEmpty {
                    Text("Share feedback, describe a bug, or suggest an improvement…").font(.body).foregroundStyle(.tertiary)
                        .fixedSize(horizontal: false, vertical: true).padding(.horizontal, 11).padding(.vertical, 10).allowsHitTesting(false)
                }
            }
            if feedbackText.count >= 6_000 {
                HStack(spacing: 6) {
                    Spacer(minLength: 0)
                    Text(feedbackText.count > FeedbackSubmitter.maxMessageCharacters
                        ? "\(feedbackText.count.formatted()) / \(FeedbackSubmitter.maxMessageCharacters.formatted()) chars (Direct Send trims at \(FeedbackSubmitter.maxMessageCharacters.formatted()))"
                        : "\(feedbackText.count.formatted()) / \(FeedbackSubmitter.maxMessageCharacters.formatted()) chars")
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(feedbackText.count > FeedbackSubmitter.maxMessageCharacters ? .orange : .secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            AdaptiveSplitRow(spacing: 6, verticalSpacing: 8, minSpacer: 4, trailingWrap: .flow) {
                HStack(spacing: 6) {
                    attachButton
                    attachmentByteCounter
                }
            } trailing: {
                feedbackPrimaryActions
            }
            if exceedsDirectSendLimit {
                InlineNoticeBanner("Direct Send supports up to 4 images / 10 MB — use Save Package… for larger sets.", tone: .attention)
            }
            if let sendError {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange).font(.caption).padding(.top, 2).accessibilityHidden(true)
                    Text(sendError).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    Spacer(minLength: 4)
                    if !detectedSecretKinds.isEmpty { Button("Scrub Secrets") { scrubFeedbackSecrets() }.controlSize(.mini).fixedSize().layoutPriority(1) }
                }
            }
            if let receipt = sentReceipt {
                Label("Sent to Regents (\(receipt.id))\(receipt.secretsRedacted ? " · secrets redacted" : "").", systemImage: "checkmark.circle.fill")
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
            if let attachmentError { Text(attachmentError).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true) }
            if !attachments.isEmpty {
                LazyVStack(alignment: .leading, spacing: 6) {
                    ForEach(attachments) { item in
                        HStack(spacing: 8) {
                            Image(nsImage: item.thumbnail).resizable().aspectRatio(contentMode: .fill).frame(width: 34, height: 24)
                                .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).stroke(Color.primary.opacity(0.14), lineWidth: 0.5))
                            Text(item.name).font(.caption.weight(.medium)).lineLimit(1).truncationMode(.middle).help(item.name)
                            Text(CloakByteFormat.string(item.data.count)).font(.caption2.monospacedDigit()).foregroundStyle(.secondary).fixedSize()
                            Spacer(minLength: 4)
                            Button { attachments.removeAll { $0.id == item.id }; attachmentError = nil } label: {
                                Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                            }.buttonStyle(.plain).fixedSize().accessibilityLabel("Remove \(item.name)")
                        }
                    }
                }
            }
        } header: { Text("Feedback") } footer: {
            Text("Direct Send supports up to 4 images (4 MB each, 10 MB total) with EXIF metadata stripped before upload. Leave out keys, recovery phrases, and private chats.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var attachButton: some View {
        Button { pickImages() } label: { Label("Attach…", systemImage: "photo.badge.plus").fixedSize() }.controlSize(.small).fixedSize()
    }

    private var attachmentByteCounter: some View {
        Text("\(CloakByteFormat.string(totalAttachmentBytes)) / 10 MB").font(.caption.monospacedDigit()).fixedSize()
            .foregroundStyle(exceedsDirectSendLimit ? .red : .secondary)
    }

    @ViewBuilder private var feedbackPrimaryActions: some View {
        Button {
            Clipboard.copy(trimmedFeedback); markCopied("text", "Copied feedback text")
        } label: { Label(copiedKey == "text" ? "Copied" : "Copy Text", systemImage: copiedKey == "text" ? "checkmark" : "doc.on.doc").fixedSize() }
            .controlSize(.small).fixedSize().disabled(trimmedFeedback.isEmpty)
        Button("Save Package…") { saveFeedbackPackage() }.controlSize(.small).fixedSize().disabled(trimmedFeedback.isEmpty && attachments.isEmpty)
        Button("Email…") { openFeedbackEmail() }.controlSize(.small).fixedSize()
        Button { Task { await submitFeedback(forScreen: nil) } } label: {
            if sendingTarget == "feedback" { HStack(spacing: 5) { ProgressView().controlSize(.mini); Text("Sending…") }.fixedSize() }
            else { Label("Send", systemImage: "paperplane.fill").fixedSize() }
        }
        .buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
        .disabled(isSendingAny || (trimmedFeedback.isEmpty && attachments.isEmpty) || exceedsDirectSendLimit)
        .tip(exceedsDirectSendLimit ? "Direct Send supports up to 4 images / 10 MB — use Save Package… for larger sets." : "Send feedback directly to Regents.")
        .accessibilityLabel("Send feedback to Regents")
    }

    @ViewBuilder
    private var recentSubmissionsSection: some View {
        let profile = AppSettings.standard.effectiveSecurityProfile
        let center = FeedbackNotificationCenter.shared
        if profile == .privateCloud && !center.records.isEmpty {
            Section {
                ForEach(center.records.prefix(5)) { record in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 6) {
                            Image(systemName: record.isAcknowledged ? "checkmark.seal.fill" : "clock")
                                .font(.caption)
                                .foregroundStyle(record.isAcknowledged ? .green : .secondary)
                                .accessibilityHidden(true)
                            Text(record.isAcknowledged ? "Acknowledged" : "Sent")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(record.isAcknowledged ? .primary : .secondary)
                            Text(record.id)
                                .font(.caption2.monospaced())
                                .foregroundStyle(.tertiary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 4)
                            if let url = record.validatedPatchbayURL {
                                Button {
                                    confirmExternalURL = url
                                } label: {
                                    Label("Patchbay", systemImage: "arrow.up.right")
                                        .font(.caption2)
                                        .fixedSize()
                                }
                                .controlSize(.mini)
                            }
                            if record.isAcknowledged && record.dismissedAt == nil {
                                Button("Dismiss") {
                                    center.dismiss(id: record.id)
                                }
                                .controlSize(.mini)
                                .fixedSize()
                            }
                        }
                        Text(record.preview)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                        if let note = record.acknowledgmentNote, !note.isEmpty {
                            Text("Regents: \(note)")
                                .font(.caption)
                                .foregroundStyle(.primary)
                                .fixedSize(horizontal: false, vertical: true)
                                .textSelection(.enabled)
                        }
                    }
                    .padding(.vertical, 2)
                }
            } header: {
                HStack {
                    Text("Your Recent Feedback")
                    Spacer(minLength: 8)
                    Button {
                        Task {
                            await center.refreshIfAllowed(profile: profile, force: true)
                        }
                    } label: {
                        if center.isChecking {
                            ProgressView().controlSize(.mini)
                        } else {
                            Text("Check Status")
                                .font(.caption2)
                        }
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    .disabled(center.isChecking)
                }
            }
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
                        Text("Send current Cloak screen image").font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                        Text(screenCapture.map { "Captured current Cloak window (\(CloakByteFormat.string($0.pngData.count)))" } ?? "Capture the active Cloak window locally as a PNG.")
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 4)
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        screenActionButtons
                        Spacer(minLength: 4)
                        if AppDelegate.current != nil { diagnosticsButton }
                    }
                    TMFlowLayout(spacing: 8) {
                        screenActionButtons
                        if AppDelegate.current != nil { diagnosticsButton }
                    }
                }
                if screenCapture != nil && exceedsScreenLimit {
                    InlineNoticeBanner("Including this screen exceeds 4 images or 10 MB. Remove an image, or use Save Package for attachments and Save PNG for the screen.", tone: .attention)
                }
                if let shotReceipt = screenshotSentReceipt {
                    Label("Sent screen image (\(shotReceipt.id)).", systemImage: "checkmark.circle.fill")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                }
            }.padding(.vertical, 2)

            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    patchbayLabels.frame(minWidth: 160, alignment: .leading)
                    patchbayCopyURLButton
                    Spacer(minLength: 4)
                    patchbayTrailingButtons
                }
                VStack(alignment: .leading, spacing: 8) {
                    patchbayLabels
                    TMFlowLayout(spacing: 8) {
                        patchbayCopyURLButton
                        patchbayTrailingButtons
                    }
                }
            }.padding(.vertical, 2)
        }
    }

    @ViewBuilder private var screenActionButtons: some View {
        if let shot = screenCapture {
            Button { Task { await submitFeedback(forScreen: shot) } } label: {
                if sendingTarget == "screen" { HStack(spacing: 5) { ProgressView().controlSize(.mini); Text("Sending…") }.fixedSize() }
                else { Label("Send", systemImage: "paperplane.fill").fixedSize() }
            }
            .buttonStyle(.cloakProminent).controlSize(.small).fixedSize().disabled(isSendingAny || exceedsScreenLimit).accessibilityLabel("Send current Cloak screen image")
            Button(hasScreenAttached ? "Attached ✓" : "Attach Image") { toggleAttachScreen(shot) }.controlSize(.small).fixedSize()
            Button(copiedKey == "screen" ? "Copied Image ✓" : "Copy Image") { copyScreenImage(shot) }.controlSize(.small).fixedSize()
            Button("Save PNG…") { savePNG(shot.pngData) }.controlSize(.small).fixedSize()
        } else {
            Button("Capture Screen") {
                if let shot = CloakWindowSnapshot.captureActiveWindow() { screenCapture = shot; attachmentError = nil; statusMessage = "Captured current Cloak screen" }
                else { attachmentError = "No visible Cloak window to capture — open Chat, Settings, or Library behind this sheet and try again." }
            }.controlSize(.small).fixedSize()
        }
    }

    private var diagnosticsButton: some View {
        Button("Diagnostics…") { showingDiagnostics = true }.controlSize(.small).fixedSize()
    }

    private var patchbayLabels: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("Post on regents.sh/patchbay board").font(.callout.weight(.medium)).fixedSize(horizontal: false, vertical: true)
            Text("regents.sh/patchbay/cloak").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var patchbayCopyURLButton: some View {
        Button {
            Clipboard.copy(Self.patchbayURLString); markCopied("url", "Copied Patchbay board URL")
        } label: { Image(systemName: copiedKey == "url" ? "checkmark" : "doc.on.doc").font(.caption) }
            .buttonStyle(.cloakPush).controlSize(.small).fixedSize().accessibilityLabel("Copy Patchbay board URL").tip("Copy https://regents.sh/patchbay/cloak")
    }

    @ViewBuilder private var patchbayTrailingButtons: some View {
        Button {
            Clipboard.copy(agentPrompt); markCopied("agent", "Copied agent prompt for Patchbay")
        } label: { Label(copiedKey == "agent" ? "Copied" : "Agent copy", systemImage: copiedKey == "agent" ? "checkmark" : "doc.on.doc").fixedSize() }
            .controlSize(.small).fixedSize().tip("Copy a prompt for your AI agent to post this on Patchbay")
        Button("Open Board…") { confirmExternalURL = Self.patchbayURL }.buttonStyle(.cloakProminent).controlSize(.small).fixedSize()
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
        let payloads = imagesForSend(screen: shot?.pngData)
        if overLimit(payloads) {
            sendError = "Direct Send supports up to 4 images / 10 MB — use Save Package… for larger sets."
            return
        }
        sendingTarget = shot != nil ? "screen" : "feedback"; defer { sendingTarget = nil }
        let kind: FeedbackKind = shot != nil ? (trimmedFeedback.isEmpty ? .screenshot : .bugReport) : (hasScreenAttached ? .bugReport : .feedback)
        let title = (NSApp.keyWindow ?? NSApp.mainWindow)?.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let req = FeedbackSubmissionRequest(kind: kind, message: feedbackText, appVersion: Self.release, activeView: (title?.isEmpty == false) ? title : "Regents Cloak", attachments: payloads)
        let submittedIDs = attachments.map(\.id)
        do {
            let receipt = try await FeedbackSubmitter.submit(req, securityProfile: AppSettings.standard.effectiveSecurityProfile)
            FeedbackNotificationCenter.shared.recordSubmission(
                receipt: receipt,
                kind: kind,
                preview: req.message
            )
            if shot != nil { screenshotSentReceipt = receipt } else { sentReceipt = receipt }
            if feedbackText != req.message || attachments.map(\.id) != submittedIDs {
                statusMessage = "Sent the earlier draft. Your edits are still here."
            } else if trimmedFeedback.count > FeedbackSubmitter.maxMessageCharacters {
                statusMessage = "Sent the first \(FeedbackSubmitter.maxMessageCharacters.formatted()) characters. Full draft kept."
            } else {
                if shot == nil || !trimmedFeedback.isEmpty { feedbackText = ""; attachments = []; attachmentError = nil }
                statusMessage = "\(shot != nil ? "Screen image" : "Feedback") sent (\(receipt.id))"
            }
        } catch {
            if case .secretsDetected(let kinds) = error { detectedSecretKinds = kinds }
            sendError = error.localizedDescription; statusMessage = "\(shot != nil ? "Screen image" : "Feedback") not sent"
        }
    }

    private func scrubFeedbackSecrets() {
        let (scrubbed, count) = PrivacyShield.scrubSecrets(in: feedbackText)
        feedbackText = scrubbed; detectedSecretKinds = []; sendError = nil
        statusMessage = count == 0
            ? "No secrets found"
            : (count == 1 ? "Scrubbed 1 secret — review and press Send" : "Scrubbed \(count.formatted()) secrets — review and press Send")
    }
}
