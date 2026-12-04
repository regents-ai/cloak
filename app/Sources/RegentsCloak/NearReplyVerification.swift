import CloakChat
import SwiftUI

/// The signature check belongs to the individual NEAR reply, including saved replies.
struct NearReplyVerification<Content: View>: View {
    var signature: NearResponseSignature? = nil
    var rejected: NearStop.SignatureFailure? = nil
    var answer: String? = nil
    @ViewBuilder let content: Content

    @State private var showingInfo = false
    @State private var showingResponse = false
    @State private var hoveringBorder = false
    @State private var size = CGSize.zero

    private var verified: Bool { rejected == nil && signature?.isVerified == true }
    private var tint: Color { verified ? Color(nsColor: .systemBlue) : Color(nsColor: .systemRed) }
    private var symbol: String { verified ? "checkmark.seal.fill" : "exclamationmark.shield" }

    private var title: String {
        switch rejected {
        case .invalid: "Invalid signature · reply blocked"
        case .requiredButUnavailable: "Signature unavailable · reply blocked"
        case nil:
            verified ? (signature?.kind == .providerTee ? "Model signature verified" : "Gateway signature verified")
                : "Signature unavailable"
        }
    }

    private var explanation: String {
        switch rejected {
        case .invalid: "The signature did not match this response. Cloak blocked the reply."
        case .requiredButUnavailable: "This firewall policy requires a verified NEAR signature. Cloak blocked the reply."
        case nil: signature?.tooltipDetail ?? "No signature was saved with this reply."
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button {
                showingInfo = true
            } label: {
                Label {
                    Text(title)
                        .foregroundStyle(.primary)
                } icon: {
                    Image(systemName: symbol)
                        .foregroundStyle(tint)
                }
                .font(.caption.weight(.semibold))
            }
            .buttonStyle(.borderless)
            .accessibilityHint("Shows signature details")
            .popover(isPresented: $showingInfo, arrowEdge: .bottom) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(title).font(.headline)
                    Text(explanation)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if answer != nil {
                        Button("See full response") {
                            showingInfo = false
                            showingResponse = true
                        }
                        .buttonStyle(.link)
                    }
                }
                .font(.callout)
                .padding(14)
                .frame(width: 300, alignment: .leading)
            }
            content
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(10)
        .overlay {
            if verified {
                RoundedRectangle(cornerRadius: 8)
                    .strokeBorder(tint, lineWidth: 2)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            } else {
                JaggedReplyBorder()
                    .stroke(tint, lineWidth: 2)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
        }
        .contentShape(.rect)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { size = $0 }
        .onContinuousHover { phase in
            switch phase {
            case .active(let point):
                hoveringBorder = min(point.x, point.y, size.width - point.x, size.height - point.y) <= 8
            case .ended:
                hoveringBorder = false
            }
        }
        .task(id: hoveringBorder) {
            guard hoveringBorder, !showingInfo, !showingResponse, NSApp.isActive else { return }
            do {
                try await Task.sleep(for: .milliseconds(300))
                if NSApp.isActive { showingInfo = true }
            } catch {
                // The pointer moved off the border before the popover opened.
            }
        }
        .sheet(isPresented: $showingResponse) {
            if let answer {
                responseSheet(answer)
            }
        }
    }

    private func responseSheet(_ answer: String) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("Full NEAR response").font(.headline)
                Spacer()
                Button("Done") { showingResponse = false }
                    .keyboardShortcut(.defaultAction)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Label(title, systemImage: symbol).font(.subheadline.weight(.semibold))
                    Text(explanation)
                        .foregroundStyle(.secondary)
                    Divider()
                    Text(answer)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let signature {
                        Divider()
                        Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 6) {
                            detailRow("Completion", signature.chatId)
                            detailRow("Algorithm", signature.signingAlgo?.uppercased())
                            detailRow("Signer key", signature.signingAddress)
                            detailRow("Request hash", signature.requestHash)
                            detailRow("Response hash", signature.responseHash)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .textSelection(.enabled)
            }
        }
        .padding(20)
        .frame(minWidth: 500, idealWidth: 560, minHeight: 360, idealHeight: 400)
    }

    @ViewBuilder
    private func detailRow(_ label: String, _ value: String?) -> some View {
        if let value {
            GridRow {
                Text(label).foregroundStyle(.secondary)
                Text(value).font(.system(.caption, design: .monospaced))
            }
        }
    }
}

/// The warning has a different outline as well as a color and a text label.
private struct JaggedReplyBorder: Shape {
    func path(in rect: CGRect) -> Path {
        let box = rect.insetBy(dx: 3, dy: 3)
        let points = [
            CGPoint(x: box.minX, y: box.minY), CGPoint(x: box.maxX, y: box.minY),
            CGPoint(x: box.maxX, y: box.maxY), CGPoint(x: box.minX, y: box.maxY),
        ]
        var path = Path()
        path.move(to: points[0])
        for index in points.indices {
            let start = points[index]
            let end = points[(index + 1) % points.count]
            let dx = end.x - start.x
            let dy = end.y - start.y
            let length = max(1, abs(dx) + abs(dy))
            let steps = max(1, Int(length / 10))
            for step in 1..<steps {
                let fraction = CGFloat(step) / CGFloat(steps)
                let tooth: CGFloat = step.isMultiple(of: 2) ? -2 : 2
                path.addLine(to: CGPoint(
                    x: start.x + dx * fraction - dy / length * tooth,
                    y: start.y + dy * fraction + dx / length * tooth
                ))
            }
            path.addLine(to: end)
        }
        path.closeSubpath()
        return path
    }
}
