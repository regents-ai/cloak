import CloakChat
import CloakDoor
import SwiftUI

// MARK: - Door State & Request Rows

enum DoorLine: Equatable {
    case open
    case stopped
    case opening
    case refused(Door.Refusal)

    init(_ state: Door.State, running: Bool) {
        switch state {
        case .open: self = .open
        case .closed: self = running ? .opening : .stopped
        case .refused(let refusal): self = .refused(refusal)
        }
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
        switch request.sender {
        case .app(let id): apps.first { $0.id == id }?.name ?? "Removed app"
        case .agent: "Cloak agent"
        }
    }
}

/// One chat request in Activity: App, Destination, Replacements, Charge/Status,
/// and click-through to its Receipt (for cloud requests) or texts (local).
struct RequestRow: View {
    let request: AgentRequest
    let sender: String
    let hasCloudReceipt: Bool
    let open: (() -> Void)?

    var body: some View {
        TimelineView(.everyMinute) { _ in
            let when = request.started.formatted(.relative(presentation: .named))
            let words = ([stageWords] + details + [when]).joined(separator: ", ")
            if let open {
                Button(action: open) {
                    row(when: when)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .hover(RoundedRectangle(cornerRadius: 6), outset: 4)
                .accessibilityLabel(sender)
                .accessibilityValue(words)
                .accessibilityHint(hasCloudReceipt ? "Opens the receipt for this request." : "Shows what the app wrote and what Cloak sent.")
            } else {
                row(when: when)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(sender)
                    .accessibilityValue(words)
            }
        }
    }

    private func row(when: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(sender)
                        .fontWeight(.medium)
                    if let destination = request.destination {
                        Text(destination)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    if hasCloudReceipt {
                        Text("Receipt")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                if !details.isEmpty {
                    Text(details.joined(separator: " · "))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer()
            VStack(alignment: .trailing, spacing: 2) {
                stage
                Text(when)
            }
            .font(.callout)
            .foregroundStyle(.secondary)
            if open != nil {
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.tertiary)
                    .accessibilityHidden(true)
            }
        }
    }

    @ViewBuilder
    private var stage: some View {
        switch request.stage {
        case .rewording, .sending:
            StatusPill(stageWords, .working)
        case .answered:
            if let charge = chargeLabel {
                Text(charge)
                    .monospacedDigit()
            } else {
                StatusPill(stageWords, .ready)
            }
        case .stopped(let words):
            StatusPill("Stopped", .attention)
                .tip(words)
        case .left(let paid):
            StatusPill("Disconnected", paid ? .attention : .off)
                .tip(Self.left(paid: paid))
        }
    }

    private var chargeLabel: String? {
        if let charged = request.chargedMicroUSD {
            let formatted = ArcUSDC(microUnits: charged).formattedUSD
            return request.spendStatus == .ambiguous ? "\(formatted)?" : formatted
        }
        if request.spendStatus == .reserved, let reserved = request.reservedMicroUSD {
            return "\(ArcUSDC(microUnits: reserved).formattedUSD) pending"
        }
        if request.route == .local {
            return "$0"
        }
        return nil
    }

    private var stageWords: String {
        switch request.stage {
        case .rewording: "Rewording"
        case .sending: "Sending"
        case .answered: "Answered"
        case .stopped(let words): "Stopped: \(words)"
        case .left(let paid): "Disconnected: \(Self.left(paid: paid))"
        }
    }

    private static func left(paid: Bool) -> String {
        paid
            ? "The app disconnected after this was sent. It was paid for, and the answer went unread."
            : "The app disconnected before this was sent. Nothing was paid."
    }

    private var details: [String] {
        var items = [String]()
        if request.destination == nil, let model = request.model { items.append(model) }
        if let shielded = request.shielded, shielded > 0 {
            items.append(CloudRequestInspector.replacementSummary(count: shielded))
        }
        if request.restoredPlaceholderCount > 0 {
            items.append("Names restored")
        }
        if let reworded = request.reworded, reworded > 0 {
            items.append(reworded == 1 ? "1 message reworded" : "\(reworded.formatted()) messages reworded")
        }
        if let blocked = request.blockedSecret, !blocked.isEmpty {
            items.append("Secret blocked")
        }
        if let degraded = request.privacyDegraded, !degraded.isEmpty {
            if case .stopped = request.stage {
                items.append("Smart masking failed")
            } else {
                items.append("Reduced protection")
            }
        }
        if let project = request.projectName {
            items.append(project)
        }
        if let took = request.took {
            items.append(took.formatted(.units(allowed: [.minutes, .seconds], width: .wide, fractionalPart: .show(length: 1))))
        }
        return items
    }
}

/// Local / non-receipt request texts viewer.
struct RequestTexts: View {
    let request: AgentRequest
    let sender: String
    @Environment(\.dismiss) private var dismiss

    private var went: Bool {
        switch request.stage {
        case .stopped, .left(paid: false): false
        case .rewording, .sending, .answered, .left(paid: true): true
        }
    }

    var body: some View {
        let when = request.started.formatted(date: .abbreviated, time: .shortened)
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                Text(sender)
                    .font(.headline)
                Text((request.destination ?? request.model).map { "\($0) · \(when)" } ?? when)
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            .padding(20)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if request.messages.isEmpty {
                        Text("Cloak keeps the texts of the latest \(Door.latest) requests only.")
                            .foregroundStyle(.secondary)
                    }
                    ForEach(Array(request.messages.enumerated().reversed()), id: \.offset) { _, message in
                        MessageTexts(message: message, went: went)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(20)
            }
            Divider()
            HStack {
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 16)
        }
        .frame(width: 500)
        .frame(maxHeight: 540)
        .onExitCommand { dismiss() }
    }
}

private struct MessageTexts: View {
    let message: AgentRequest.Message
    let went: Bool

    var body: some View {
        let sent = went ? "Sent" : "Reworded"
        Card {
            if message.written == message.sent {
                Pane(title: "Written", count: nil, mark: .removed) {
                    TextBox(text: .constant(message.written), label: "Written", editable: false)
                }
                Text(went ? "Sent as written" : "Not reworded")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                let diff = WordDiff(original: message.written, reworded: message.sent)
                Pane(title: "Written", count: diff.removed.count, mark: .removed) {
                    TextBox(text: .constant(message.written), label: "Written", editable: false, marks: diff.removed, mark: .removed)
                }
                Pane(title: sent, count: diff.added.count, mark: .added) {
                    TextBox(text: .constant(message.sent), label: sent, editable: false, marks: diff.added, mark: .added)
                }
            }
        }
        .accessibilityElement(children: .contain)
    }
}
