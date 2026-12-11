import CloakChat
import SwiftUI

private struct NearResponseSheetPayload: Identifiable {
    let id = UUID()
    let answer: String
}

/// Per-reply NEAR cryptographic signature verification border, popover, and full-response sheet.
struct NearReplyVerification<Content: View>: View {
    var signature: NearResponseSignature? = nil
    var rejected: NearStop.SignatureFailure? = nil
    var answer: String? = nil
    @ViewBuilder let content: Content

    @State private var showingInfo = false
    @State private var presentedResponse: NearResponseSheetPayload?
    @State private var hoveringBorder = false
    @State private var size = CGSize.zero
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @ScaledMetric(relativeTo: .caption) private var signatureLabelWidth: CGFloat = 104

    private var verified: Bool { rejected == nil && signature?.isVerified == true }
    private var tint: Color { verified ? Color(nsColor: .systemBlue) : Color(nsColor: .systemRed) }
    private var symbol: String { verified ? "checkmark.seal.fill" : "exclamationmark.shield" }

    private var title: String {
        switch rejected {
        case .invalid: "Invalid signature · reply blocked"
        case .requiredButUnavailable: "Signature unavailable · reply blocked"
        case nil: verified ? (signature?.kind == .providerTee ? "Model signature verified" : "Gateway signature verified") : "Signature unavailable"
        }
    }

    private var explanation: String {
        switch rejected {
        case .invalid: "The signature did not match this response. Cloak blocked the reply."
        case .requiredButUnavailable: "This firewall policy requires a verified NEAR signature. Cloak blocked the reply."
        case nil: signature?.tooltipDetail ?? "No signature was saved with this reply."
        }
    }

    private var signatureRows: [(label: String, value: String)] {
        guard let signature else { return [] }
        let candidates: [(String, String?)] = [
            ("Completion", signature.chatId),
            ("Algorithm", signature.signingAlgo?.uppercased()),
            ("Signer key", signature.signingAddress),
            ("Request hash", signature.requestHash),
            ("Response hash", signature.responseHash),
        ]
        return candidates.compactMap { label, raw in
            guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
            return (label, trimmed)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button { showingInfo = true } label: {
                Label { Text(title).foregroundStyle(.primary) } icon: { Image(systemName: symbol).foregroundStyle(tint) }
                    .font(.caption.weight(.semibold))
            }
            .buttonStyle(.borderless)
            .accessibilityHint("Shows signature details")
            .popover(isPresented: $showingInfo, arrowEdge: .bottom) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(title).font(.headline).fixedSize(horizontal: false, vertical: true)
                    Text(explanation).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if let answer {
                        Button("See full response") {
                            showingInfo = false
                            presentedResponse = NearResponseSheetPayload(answer: answer)
                        }.buttonStyle(.link)
                    }
                }
                .font(.callout).padding(14).frame(minWidth: 260, idealWidth: 320, maxWidth: 360, alignment: .leading)
            }
            content
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(10)
        .overlay {
            Group {
                if verified { RoundedRectangle(cornerRadius: 8).strokeBorder(tint, lineWidth: 2) }
                else { JaggedReplyBorder().stroke(tint, lineWidth: 2) }
            }
            .allowsHitTesting(false).accessibilityHidden(true)
        }
        .contentShape(.rect)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { size = $0 }
        .onContinuousHover { phase in
            switch phase {
            case .active(let point): hoveringBorder = min(point.x, point.y, size.width - point.x, size.height - point.y) <= 8
            case .ended: hoveringBorder = false
            }
        }
        .task(id: hoveringBorder) {
            guard hoveringBorder, !showingInfo, presentedResponse == nil, NSApp.isActive else { return }
            if (try? await Task.sleep(for: .milliseconds(300))) != nil, NSApp.isActive { showingInfo = true }
        }
        .sheet(item: $presentedResponse) { payload in
            responseSheet(payload.answer)
        }
    }

    private func responseSheet(_ answer: String) -> some View {
        let rows = signatureRows
        let trimmedAnswer = answer.trimmingCharacters(in: .whitespacesAndNewlines)
        return VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Text("Full NEAR response").font(.headline).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                Button("Done") { presentedResponse = nil }.keyboardShortcut(.cancelAction).fixedSize().layoutPriority(1)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Label {
                        Text(title).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
                    } icon: {
                        Image(systemName: symbol).foregroundStyle(tint)
                    }
                    .font(.subheadline.weight(.semibold))
                    Text(explanation).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    Divider()
                    if trimmedAnswer.isEmpty {
                        Text("No response text.").foregroundStyle(.secondary)
                    } else {
                        Text(answer).fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if !rows.isEmpty {
                        Divider()
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(rows, id: \.label) { row in
                                if dynamicTypeSize.isAccessibilitySize {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(row.label).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                                        CopyableAddressRow(value: row.value, copyTitle: "Copy \(row.label.lowercased())", wrap: true)
                                    }
                                } else {
                                    CopyableAddressRow(row.label, value: row.value, copyTitle: "Copy \(row.label.lowercased())", wrap: true, labelWidth: signatureLabelWidth)
                                }
                            }
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
            }
        }
        .padding(20)
        .frame(minWidth: 360, idealWidth: 560, minHeight: 320, idealHeight: 420)
        .dismissOnSheetRequest { presentedResponse = nil }
    }
}

private struct JaggedReplyBorder: Shape {
    func path(in rect: CGRect) -> Path {
        let box = rect.insetBy(dx: 3, dy: 3)
        let points = [CGPoint(x: box.minX, y: box.minY), CGPoint(x: box.maxX, y: box.minY),
                      CGPoint(x: box.maxX, y: box.maxY), CGPoint(x: box.minX, y: box.maxY)]
        var path = Path(); path.move(to: points[0])
        for index in points.indices {
            let start = points[index], end = points[(index + 1) % points.count]
            let dx = end.x - start.x, dy = end.y - start.y
            let length = max(1, abs(dx) + abs(dy)), steps = max(1, Int(length / 10))
            for step in 1..<steps {
                let fraction = CGFloat(step) / CGFloat(steps), tooth: CGFloat = step.isMultiple(of: 2) ? -2 : 2
                path.addLine(to: CGPoint(x: start.x + dx * fraction - dy / length * tooth, y: start.y + dy * fraction + dx / length * tooth))
            }
            path.addLine(to: end)
        }
        path.closeSubpath()
        return path
    }
}
