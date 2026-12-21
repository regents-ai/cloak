import AppKit
import CloakDoor
import SwiftUI

extension BoundlessMode {
    /// Only the owner can start a task, on an exact quote. No session survives relaunch.
    struct TaskSession: Identifiable {
        let id = UUID()
        let scope: Door.BoundlessScope
        let name, payer, payee, asset: String
        let perCall, budget: UInt64
        let deadline = ContinuousClock.now.advanced(by: .seconds(3600))
        let ends = Date.now.addingTimeInterval(3600)
        var used: UInt64 = 0
        var remaining: UInt64 { budget - used }
        var live: Bool { .now < deadline && .now < ends }

        func accepts(_ entry: BoundlessReceipt) -> Bool {
            live && entry.payer == payer && entry.payee == payee && entry.asset == asset
                && entry.amount <= min(perCall, remaining)
        }
    }

    func endTask() {
        taskSession = nil
        if let taskAttempt { AppDelegate.current?.door.stopBoundlessRequest(taskAttempt) }
    }

    func recheckTaskSessionPolicy(door: Door? = nil) {
        guard let session = taskSession else { return }
        let activeDoor = door ?? AppDelegate.current?.door
        let currentPolicy = AppSettings.spendPolicy(in: .standard)
        if !session.live || settings.doorPaused || refusal != nil || currentPolicy != session.scope.spending {
            endTask()
            return
        }
        if let activeDoor {
            let app = activeDoor.apps.first { $0.id == session.scope.appID }
            let grants = activeDoor.boundlessGrantIDs(session.scope.appID)
            let appInvalid = app.map { $0.policy != session.scope.rules || $0.policy.isPaused || $0.policy.localOnly } ?? false
            if appInvalid || grants != session.scope.grants {
                endTask()
            }
        }
    }

    func approveApp(_ app: Door.BoundlessRequest, entry: BoundlessReceipt, preview: String, estimate: String,
                    limit: UInt64) async throws -> UInt64? {
        let network = entry.rail
        let options = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 320, height: 28))
        options.addItem(withTitle: "This request only")
        let budgets: [UInt64] = [50_000, 100_000, 250_000]
        let eligible = app.scope != nil && taskSession == nil && network == .base
        if eligible {
            for total in budgets where total > entry.amount {
                options.addItem(withTitle: "1 hour · \(network.money(total)) total")
                options.lastItem?.representedObject = total
            }
            options.setAccessibilityLabel("Spending permission")
        }
        let review = NSStackView()
        review.orientation = .vertical
        review.alignment = .leading
        review.spacing = 10
        let cardHost = NSHostingView(
            rootView: BoundlessAppApprovalSummary(
                appName: app.appName,
                model: entry.model,
                rail: network,
                amount: network.money(entry.amount),
                estimate: estimate,
                preview: preview,
                onTogglePreview: {}
            )
        )
        let resizeCard: @MainActor () -> Void = { [weak self, weak review, weak cardHost] in
            guard let review, let cardHost else { return }
            cardHost.setFrameSize(NSSize(width: 348, height: cardHost.fittingSize.height))
            review.setFrameSize(review.fittingSize)
            self?.reviewWindow?.layout()
        }
        cardHost.rootView = BoundlessAppApprovalSummary(
            appName: app.appName,
            model: entry.model,
            rail: network,
            amount: network.money(entry.amount),
            estimate: estimate,
            preview: preview,
            onTogglePreview: {
                RunLoop.main.perform(inModes: [.modalPanel, .default]) {
                    MainActor.assumeIsolated { resizeCard() }
                }
            }
        )
        cardHost.setFrameSize(NSSize(width: 348, height: cardHost.fittingSize.height))
        review.addArrangedSubview(cardHost)
        if eligible {
            review.addArrangedSubview(options)
        }
        review.setFrameSize(review.fittingSize)
        var details = ""
        if eligible, let scope = app.scope {
            details = "Task \(scope.job.uuidString.prefix(8)) · \(network.money(limit)) max per request\n"
                + "Timed access sends this task’s text and pays automatically. The total includes this payment, before refunds."
        }
        let ok = await confirm(title: "Approve Boundless payment?",
                               text: details, action: "Pay \(network.money(entry.amount))", accessory: review)
        if !ok { throw PaymentCancelled() }
        return options.selectedItem?.representedObject as? UInt64
    }
}

/// Show only the messages from this quote, even if another chat is now active.
struct BoundlessPaymentHeader: View {
    let preview: String
    var inlinePreview = false
    var onToggleInline: (() -> Void)? = nil
    @State private var viewingChat = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                RegentsMarkGlyph(width: 18)
                Text("Cloak").fontWeight(.medium)
                Image(systemName: "chevron.right").font(.caption2).foregroundStyle(.tertiary).accessibilityHidden(true)
                BrandLogoView(asset: .boundless, size: 17).accessibilityHidden(true)
                Text("Boundless").fontWeight(.semibold)
                Spacer(minLength: 8)
                if inlinePreview {
                    Button(viewingChat ? "Hide chat" : "View chat") {
                        viewingChat.toggle()
                        onToggleInline?()
                    }
                    .buttonStyle(.link).fixedSize()
                    .help("Show the messages sent for this quote while this prompt stays open")
                } else {
                    Button("View chat") { viewingChat.toggle() }
                        .buttonStyle(.link).fixedSize()
                        .help("Show the messages sent for this quote")
                        .popover(isPresented: $viewingChat) {
                            let content = Text(verbatim: preview).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading).padding(16)
                            ViewThatFits(in: .vertical) {
                                content.fixedSize(horizontal: false, vertical: true)
                                ScrollView { content }
                            }.frame(width: 392).frame(maxHeight: 320)
                        }
                }
            }.font(.callout)
            if inlinePreview && viewingChat {
                ScrollView {
                    Text(verbatim: preview)
                        .font(.caption)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                }
                .frame(maxWidth: .infinity, minHeight: 72, maxHeight: 168)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.separator))
            }
        }
    }
}

/// Structured payment summary for Connected App approval modals (keeps View chat inline inside NSAlert).
private struct BoundlessAppApprovalSummary: View {
    let appName: String
    let model: String
    let rail: BoundlessRail
    let amount: String
    let estimate: String
    let preview: String
    let onTogglePreview: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            BoundlessPaymentHeader(preview: preview, inlinePreview: true, onToggleInline: onTogglePreview)
            Divider()
            VStack(alignment: .leading, spacing: 4) {
                row("App", value: appName)
                row("Model", value: BoundlessMode.modelTitle(model), help: model)
                HStack(spacing: 6) {
                    Text("Chain").foregroundStyle(.secondary).frame(width: 56, alignment: .leading)
                    BrandLogoView(asset: .base, size: 12)
                    Text(rail.label)
                }
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("Amount").foregroundStyle(.secondary).frame(width: 56, alignment: .leading)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(amount) upfront").fontWeight(.semibold).monospacedDigit()
                        Text(estimate).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            .font(.callout)
        }
        .frame(width: 348, alignment: .leading)
    }

    private func row(_ label: String, value: String, help: String? = nil) -> some View {
        HStack(spacing: 6) {
            Text(label).foregroundStyle(.secondary).frame(width: 56, alignment: .leading)
            Text(verbatim: value).lineLimit(1).truncationMode(.middle).help(help ?? value)
        }
    }
}

struct BoundlessTaskRow: View {
    let payments: BoundlessMode
    var body: some View {
        if let session = payments.taskSession {
            TimelineView(.periodic(from: .now, by: 1)) { _ in
                if session.live {
                    AdaptiveSplitRow(leadingMinWidth: 120) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(verbatim: session.name).lineLimit(1).truncationMode(.middle).fontWeight(.medium)
                            Text(verbatim: BoundlessMode.modelTitle(session.scope.model))
                                .font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                            ProgressView(value: Double(session.used), total: Double(session.budget))
                                .accessibilityLabel("Upfront payments")
                        }
                    } trailing: {
                        HStack(spacing: 10) {
                            VStack(alignment: .trailing, spacing: 2) {
                                Text("\(BoundlessRail.base.money(session.remaining)) left").monospacedDigit()
                                Text(session.ends, style: .timer).font(.caption).monospacedDigit().foregroundStyle(.secondary)
                            }.help("Upfront limit for task \(session.scope.job.uuidString). Refunds don’t increase it.")
                            Button("Stop", systemImage: "stop.fill") { payments.endTask() }
                                .help("End spending permission and stop the current request")
                        }
                    }
                }
            }
        }
    }
}

struct BoundlessAppAccess: View {
    let payments: BoundlessMode
    let model: String
    var onOpenBoundless: (() -> Void)? = nil

    var body: some View {
        AdaptiveSplitRow {
            HStack(spacing: 5) {
                Text(!payments.rail.isBase ? "Base required" : "Ask before paying")
                InfoButton("Spending permission", note:
                    "• Approve one request or one task\n• One app and model for up to an hour"
                        + "\n• Upfront payments count toward the limit\n• Stop anytime in Apps")
            }
        } trailing: {
            if !payments.rail.isBase {
                Button("Open Boundless") {
                    if let onOpenBoundless { onOpenBoundless() }
                    else { AppDelegate.current?.showPrivateCloudSettings(.boundless) }
                }
            } else if payments.rail == .sepolia {
                Text("Test USDC · X-Cloak-Boundless-Network: eip155:84532").font(.caption).textSelection(.enabled)
            } else {
                Button("Copy Agent Setup", systemImage: "doc.on.doc") {
                    let model = model.trimmingCharacters(in: .whitespacesAndNewlines)
                    Clipboard.copy("""
                    Use your existing Cloak connection. POST text to /v1/chat/completions.
                    Model: \(model.isEmpty ? "one exact ID from /v1/models" : model). Include max_tokens. No tools or attachments.
                    X-Cloak-Route: boundless_x402
                    X-Cloak-Session-ID: a new UUID for this task, reused only within the task
                    Idempotency-Key: a new UUID per request, unchanged on retries
                    Wait for owner approval. On cancellation, a limit or uncertain payment, stop. Never retry under a new key.
                    """)
                }
                .help("Copy instructions without a key or spending permission")
            }
        }
        .task(id: payments.rail) {
            if payments.rail.isBase, payments.models.isEmpty { await payments.refreshModels() }
        }
    }
}
