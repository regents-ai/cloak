import CloakChat
import CloakDoor
import SwiftUI

enum DoorLine: Equatable {
    case open, stopped, opening, refused(Door.Refusal)
    init(_ state: Door.State, running: Bool) {
        switch state { case .open: self = .open; case .closed: self = running ? .opening : .stopped; case .refused(let r): self = .refused(r) }
    }
}
extension Door.Refusal {
    var words: String {
        switch self {
        case .appsUnread: "Cloak couldn't read your apps, so they can't connect."
        case .portTaken(let port): "Another app is using port \(String(port)). Choose another, or quit that app."
        case .address: "The address couldn't be opened."
        }
    }
}
extension Door {
    func sender(of request: AgentRequest) -> String {
        if let name = request.senderName, !name.isEmpty { return name }
        return switch request.sender { case .app(let id): apps.first { $0.id == id }?.name ?? "Connection test"; case .agent: "Cloak agent" }
    }
    var contextMCPConfigSnippet: String {
        "{\n  \"mcpServers\": {\n    \"cloak-context\": {\n      \"type\": \"http\",\n      \"url\": \"\(contextMCPURL)\",\n      \"headers\": {\n        \"Authorization\": \"Bearer <YOUR_CLOAK_APP_KEY>\"\n      }\n    }\n  }\n}"
    }
}

struct RequestRow: View {
    let request: AgentRequest; let sender: String; let hasCloudReceipt: Bool; let open: (() -> Void)?
    var body: some View {
        TimelineView(.everyMinute) { _ in
            let when = request.started.formatted(.relative(presentation: .named)), words = ([stageWords] + details + [when]).joined(separator: ", ")
            if let open {
                Button(action: open) { row(when: when).contentShape(.rect) }.buttonStyle(.plain).hover(RoundedRectangle(cornerRadius: 6), outset: 4)
                    .accessibilityLabel(sender).accessibilityValue(words).accessibilityHint(hasCloudReceipt ? "Opens the receipt for this request." : "Shows what the app wrote and what Cloak sent.")
            } else { row(when: when).accessibilityElement(children: .ignore).accessibilityLabel(sender).accessibilityValue(words) }
        }
    }
    private func row(when: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(sender).fontWeight(.medium).lineLimit(2).tip(sender)
                    if let destination = request.destination { Text(destination).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).tip(destination) }
                    if hasCloudReceipt { Text("Receipt").font(.caption).foregroundStyle(.secondary).fixedSize() }
                }
                if !details.isEmpty { Text(details.map { "\u{2068}\($0)\u{2069}" }.joined(separator: " · ")).font(.callout).foregroundStyle(.secondary) }
            }
            Spacer(minLength: 6)
            VStack(alignment: .trailing, spacing: 2) { stage; Text(when).monospacedDigit() }.font(.callout).foregroundStyle(.secondary).fixedSize()
            if open != nil { Image(systemName: "chevron.right").flipsForRightToLeftLayoutDirection(true).font(.caption.weight(.semibold)).foregroundStyle(.tertiary).accessibilityHidden(true) }
        }
    }
    @ViewBuilder private var stage: some View {
        switch request.stage {
        case .rewording, .sending: CalmStatusLabel(stageWords, .working)
        case .answered: if let charge = chargeLabel { Text(charge).monospacedDigit() } else { CalmStatusLabel(stageWords, .ready) }
        case .stopped(let words): CalmStatusLabel("Stopped", .attention).tip(words)
        case .left(let paid): CalmStatusLabel("Disconnected", paid ? .attention : .off).tip(left(paid: paid))
        }
    }
    private var chargeLabel: String? {
        if let charged = request.chargedMicroUSD { let f = ArcUSDC(microUnits: charged).formattedUSD; return request.spendStatus == .ambiguous ? "\(f)?" : f }
        if request.spendStatus == .reserved, let r = request.reservedMicroUSD { return "\(ArcUSDC(microUnits: r).formattedUSD) pending" }
        return request.route == .local ? "$0" : nil
    }
    private var stageWords: String {
        if request.route == .boundlessX402, request.stage == .sending, request.spendStatus == nil {
            return request.sentReceipt == nil ? "Review" : "Pricing"
        }
        return switch request.stage {
        case .rewording: "Rewording"; case .sending: "Sending"; case .answered: "Answered"
        case .stopped(let words): "Stopped: \(words)"
        case .left(let paid): "Disconnected: \(left(paid: paid))"
        }
    }
    private func left(paid: Bool) -> String {
        if request.route == .boundlessX402, let receipt = request.sentReceipt { return receipt.spending.detail }
        return paid
            ? "The app disconnected after this was sent. It was paid for, and the answer went unread."
            : "The app disconnected before this was sent. Nothing was paid."
    }
    private var details: [String] {
        var items = [String]()
        if request.route == .boundlessX402 {
            if request.spendStatus == .ambiguous { items.append("Payment unconfirmed") }
            if request.spendStatus == .released { items.append("No payment signed") }
        }
        if request.destination == nil, let model = request.model { items.append(model) }
        if let shielded = request.shielded, shielded > 0 { items.append(CloudRequestInspector.replacementSummary(count: shielded)) }
        if request.restoredPlaceholderCount > 0 { items.append("Names restored") }
        if let cached = request.cachedPromptTokens, cached > 0 {
            let k = cached >= 1_000
                ? "\((Double(cached) / 1000.0).formatted(.number.precision(.fractionLength(1))))k"
                : cached.formatted()
            items.append(request.cacheHitPercent.map { "Cache hit \($0)% (\(k) tok)" } ?? "\(k) cached tok")
        }
        if request.leanTokensSaved > 0 { items.append("Lean saved ~\(request.leanTokensSaved.formatted()) tok") }
        if request.healedToolCalls > 0 { items.append(request.healedToolCalls == 1 ? "1 tool call healed" : "\(request.healedToolCalls.formatted()) tool calls healed") }
        if request.loopTrimmedTokens > 0 { items.append("Loop cut · ~\(request.loopTrimmedTokens.formatted()) tok") }
        if let reworded = request.reworded, reworded > 0 { items.append(reworded == 1 ? "1 message reworded" : "\(reworded.formatted()) messages reworded") }
        if let blocked = request.blockedSecret, !blocked.isEmpty { items.append("Secret blocked") }
        if let degraded = request.privacyDegraded, !degraded.isEmpty { if case .stopped = request.stage { items.append("Smart masking failed") } else { items.append("Reduced protection") } }
        if let project = request.projectName { items.append(project) }
        if let took = request.took { items.append(took.formatted(.units(allowed: [.minutes, .seconds], width: .wide, fractionalPart: .show(length: 1)))) }
        return items
    }
}

struct RequestTexts: View {
    let request: AgentRequest; let sender: String; @Environment(\.dismiss) private var dismiss
    private var went: Bool {
        if request.route == .boundlessX402 { return request.sentReceipt != nil }
        return switch request.stage {
        case .stopped, .left(paid: false): false
        case .rewording, .sending, .answered, .left(paid: true): true
        }
    }
    private var emptyMessageCopy: String {
        switch request.stage {
        case .stopped, .left(paid: false), .rewording, .sending:
            "No message text was captured for this request."
        case .answered, .left(paid: true):
            "No message text available. Cloak keeps the texts of the latest \(Door.latest.formatted()) requests only."
        }
    }
    var body: some View {
        let when = request.started.formatted(date: .abbreviated, time: .shortened)
        let target = [request.destination, request.model]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty }
        ActionSheetChrome(title: sender, subtitle: target.map { "\($0) · \(when)" } ?? when, width: 500, minHeight: 300, height: 440, maxHeight: 540, onDismissRequest: { dismiss() }) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    if case .stopped(let reason) = request.stage {
                        InlineNoticeBanner(
                            reason, title: went ? "Reply stopped" : "Stopped before sending",
                            tone: request.blockedSecret != nil ? .blocked : .attention)
                    }
                    if request.messages.isEmpty { Text(emptyMessageCopy).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
                    ForEach(Array(request.messages.enumerated().reversed()), id: \.offset) { idx, message in
                        if idx < request.messages.count - 1 { Divider() }; MessageTexts(message: message, went: went)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(18)
            }
        } footer: { Spacer(); Button("Done") { dismiss() }.keyboardShortcut(.defaultAction).fixedSize() }.onExitCommand { dismiss() }
    }
}

private struct MessageTexts: View {
    let message: AgentRequest.Message; let went: Bool
    var body: some View {
        let sent = went ? "Sent" : "Reworded"
        VStack(alignment: .leading, spacing: 10) {
            if message.written == message.sent {
                Pane(title: "Written", count: nil, mark: .removed) { TextBox(text: .constant(message.written), label: "Written", editable: false) }
                Text(went ? "Sent as written" : "Not reworded").font(.callout).foregroundStyle(.secondary)
            } else {
                let diff = WordDiff(original: message.written, reworded: message.sent)
                if diff.tooLargeForDiff {
                    Pane(title: "Written", count: nil, mark: .removed) { TextBox(text: .constant(message.written), label: "Written", editable: false) }
                    Pane(title: sent, count: nil, mark: .added) { TextBox(text: .constant(message.sent), label: sent, editable: false) }
                    Text("Too long for word-by-word highlight (showing full text).").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    Pane(title: "Written", count: diff.removed.count, mark: .removed) { TextBox(text: .constant(message.written), label: "Written", editable: false, marks: diff.removed, mark: .removed) }
                    Pane(title: sent, count: diff.added.count, mark: .added) { TextBox(text: .constant(message.sent), label: sent, editable: false, marks: diff.added, mark: .added) }
                }
            }
        }.accessibilityElement(children: .contain)
    }
}
