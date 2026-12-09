import AppKit
import CloakChat
import SwiftUI

/// Display LaTeX math block rendered natively in SwiftUI with horizontal
/// scrolling and a quiet top-right Copy LaTeX button matching `CodeBlock`.
struct MathBlock: View {
    let latex: String
    @State private var hovering = false
    @ScaledMetric(relativeTo: .title3) private var mathSize: CGFloat = 16.5

    var body: some View {
        ZStack(alignment: .topTrailing) {
            ScrollView(.horizontal) {
                MathNodesView(nodes: LatexMath.parse(latex), fontSize: mathSize)
                    .padding(.horizontal, 18).padding(.vertical, 14).padding(.trailing, 24)
                    .frame(minWidth: 120)
            }
            .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
            .frame(maxWidth: .infinity, alignment: .center)

            FloatingCopyPill(text: latex, label: "Copy LaTeX", copiedTip: "Copied LaTeX", hovering: hovering, idleOpacity: 0.25)
        }
        .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.75))
        .onHover { hovering = $0 }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Equation: \(latex)")
    }
}

private struct MathNodesView: View {
    let nodes: [LatexMath.Node]
    let fontSize: CGFloat
    var depth: Int = 0

    var body: some View {
        HStack(alignment: .center, spacing: 1) {
            ForEach(nodes.indices, id: \.self) { MathNodeView(node: nodes[$0], fontSize: fontSize, depth: depth) }
        }
    }
}

private struct MathNodeView: View {
    let node: LatexMath.Node
    let fontSize: CGFloat
    var depth: Int = 0

    var body: some View {
        if depth >= LatexMath.maxNestingDepth { Text(verbatim: LatexMath.inlineRuns(from: [node]).map(\.text).joined()).font(mathFont(size: fontSize, italic: false)) }
        else { nodeBody }
    }

    @ViewBuilder private var nodeBody: some View {
        let next = depth + 1
        switch node {
        case .symbol(let text, let italic):
            Text(verbatim: text).font(mathFont(size: fontSize, italic: italic))
        case .binaryOp(let op):
            Text(verbatim: op).font(mathFont(size: fontSize, italic: false)).padding(.horizontal, max(2.5, fontSize * 0.2))
        case .relation(let rel):
            Text(verbatim: rel).font(mathFont(size: fontSize, italic: false)).padding(.horizontal, max(3.5, fontSize * 0.28))
        case .bigOp(let op, _):
            let isWord = op.unicodeScalars.allSatisfy(\.isASCII)
            Text(verbatim: op).font(mathFont(size: isWord ? fontSize : fontSize * 1.45, italic: false)).padding(.horizontal, 2)
        case .text(let s, let style):
            Text(verbatim: s).font(styledFont(style: style, size: fontSize))
        case .script(let base, let sub, let sup, let stacked):
            scriptView(base: base, sub: sub, sup: sup, stacked: stacked)
        case .fraction(let numerator, let denominator, let hasBar):
            let childSize = max(10.5, fontSize * 0.84)
            VStack(spacing: hasBar ? 2 : 3) {
                MathNodesView(nodes: numerator, fontSize: childSize, depth: next).padding(.horizontal, 3)
                if hasBar { Rectangle().fill(Color.primary.opacity(0.85)).frame(height: 1) }
                MathNodesView(nodes: denominator, fontSize: childSize, depth: next).padding(.horizontal, 3)
            }
            .fixedSize(horizontal: true, vertical: false)
            .padding(.horizontal, 3)
        case .radical(let index, let radicand):
            radicalView(index: index, radicand: radicand)
        case .accent(let kind, let body):
            accentView(kind: kind, body: body)
        case .delimited(let left, let right, let body):
            delimited(left: left, right: right, spacing: 2) { MathNodesView(nodes: body, fontSize: fontSize, depth: next) }
        case .matrix(let kind, let rows):
            matrixView(kind: kind, rows: rows)
        case .space(let width):
            Spacer().frame(width: max(0, CGFloat(width)))
        case .group(let inner):
            MathNodesView(nodes: inner, fontSize: fontSize, depth: next)
        }
    }

    @ViewBuilder
    private func scriptView(base: LatexMath.Node, sub: [LatexMath.Node]?, sup: [LatexMath.Node]?, stacked: Bool) -> some View {
        let scriptSize = max(9.5, fontSize * 0.68), next = depth + 1
        if stacked {
            VStack(spacing: 1) {
                if let sup, !sup.isEmpty { MathNodesView(nodes: sup, fontSize: scriptSize, depth: next) }
                MathNodeView(node: base, fontSize: fontSize, depth: next)
                if let sub, !sub.isEmpty { MathNodesView(nodes: sub, fontSize: scriptSize, depth: next) }
            }
            .padding(.horizontal, 2)
        } else {
            HStack(alignment: .center, spacing: 0.5) {
                MathNodeView(node: base, fontSize: fontSize, depth: next)
                if let sup, !sup.isEmpty, let sub, !sub.isEmpty {
                    VStack(alignment: .leading, spacing: max(1, fontSize * 0.08)) {
                        MathNodesView(nodes: sup, fontSize: scriptSize, depth: next)
                        MathNodesView(nodes: sub, fontSize: scriptSize, depth: next)
                    }
                } else if let sup, !sup.isEmpty {
                    MathNodesView(nodes: sup, fontSize: scriptSize, depth: next).offset(y: -fontSize * 0.36)
                } else if let sub, !sub.isEmpty {
                    MathNodesView(nodes: sub, fontSize: scriptSize, depth: next).offset(y: fontSize * 0.32)
                }
            }
        }
    }

    private func radicalView(index: [LatexMath.Node]?, radicand: [LatexMath.Node]) -> some View {
        let next = depth + 1
        return HStack(alignment: .bottom, spacing: 0) {
            ZStack(alignment: .topLeading) {
                RadicalHookShape()
                    .stroke(Color.primary.opacity(0.9), style: StrokeStyle(lineWidth: 1.2, lineCap: .round, lineJoin: .round))
                    .frame(width: max(10, fontSize * 0.65))
                if let index, !index.isEmpty {
                    MathNodesView(nodes: index, fontSize: max(8.5, fontSize * 0.56), depth: next).offset(x: 1, y: -2)
                }
            }
            MathNodesView(nodes: radicand, fontSize: fontSize, depth: next)
                .padding(.horizontal, 4).padding(.top, 3)
                .overlay(alignment: .top) { Rectangle().fill(Color.primary.opacity(0.9)).frame(height: 1.15) }
        }
        .fixedSize(horizontal: true, vertical: true)
        .padding(.horizontal, 2)
    }

    @ViewBuilder
    private func accentView(kind: LatexMath.Accent, body: [LatexMath.Node]) -> some View {
        let next = depth + 1
        switch kind {
        case .bar, .underline:
            VStack(spacing: 1) {
                if kind == .bar { Rectangle().fill(Color.primary.opacity(0.9)).frame(height: 1) }
                MathNodesView(nodes: body, fontSize: fontSize, depth: next)
                if kind == .underline { Rectangle().fill(Color.primary.opacity(0.9)).frame(height: 1) }
            }
            .fixedSize(horizontal: true, vertical: false)
        case .vec:   accentGlyph("→", size: max(9, fontSize * 0.58), spacing: -2, body: body)
        case .hat:   accentGlyph("^", size: max(10, fontSize * 0.65), spacing: -4, body: body)
        case .tilde: accentGlyph("˜", size: max(10, fontSize * 0.65), spacing: -4, body: body)
        case .dot:   accentGlyph("·", size: max(12, fontSize * 0.78), weight: .bold, spacing: -4, body: body)
        case .ddot:  accentGlyph("··", size: max(10, fontSize * 0.66), weight: .bold, spacing: -4, body: body)
        }
    }

    private func accentGlyph(_ glyph: String, size: CGFloat, weight: Font.Weight = .regular, spacing: CGFloat, body: [LatexMath.Node]) -> some View {
        VStack(spacing: spacing) {
            Text(glyph).font(.system(size: size, weight: weight, design: .serif))
            MathNodesView(nodes: body, fontSize: fontSize, depth: depth + 1)
        }
    }

    private func delimited<Content: View>(left: String, right: String, spacing: CGFloat, @ViewBuilder content: () -> Content) -> some View {
        HStack(alignment: .center, spacing: spacing) {
            if !left.isEmpty { StretchDelimiter(symbol: left, fontSize: fontSize) }
            content()
            if !right.isEmpty { StretchDelimiter(symbol: right, fontSize: fontSize) }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder
    private func matrixView(kind: LatexMath.MatrixKind, rows: [[[LatexMath.Node]]]) -> some View {
        let next = depth + 1
        let content = Grid(horizontalSpacing: kind == .aligned ? 4 : 12, verticalSpacing: 6) {
            ForEach(rows.indices, id: \.self) { rowIdx in
                let row = rows[rowIdx]
                GridRow {
                    ForEach(row.indices, id: \.self) { colIdx in
                        let alignment: HorizontalAlignment = kind == .aligned
                            ? (colIdx.isMultiple(of: 2) ? .trailing : .leading)
                            : (kind == .cases ? .leading : .center)
                        MathNodesView(nodes: row[colIdx], fontSize: fontSize, depth: next).gridColumnAlignment(alignment)
                    }
                }
            }
        }
        .padding(.vertical, 2)

        switch kind {
        case .paren: delimited(left: "(", right: ")", spacing: 3) { content }
        case .bracket: delimited(left: "[", right: "]", spacing: 3) { content }
        case .brace: delimited(left: "{", right: "}", spacing: 3) { content }
        case .cases: delimited(left: "{", right: "", spacing: 5) { content }
        case .pipe: delimited(left: "|", right: "|", spacing: 3) { content }
        case .doublePipe: delimited(left: "‖", right: "‖", spacing: 3) { content }
        case .plain, .aligned, .gathered: content
        }
    }

    private func mathFont(size: CGFloat, italic: Bool) -> Font {
        let base = Font.system(size: size, design: .serif)
        return italic ? base.italic() : base
    }

    private func styledFont(style: LatexMath.TextStyle, size: CGFloat) -> Font {
        switch style {
        case .roman, .blackboard: .system(size: size, design: .serif)
        case .bold: .system(size: size, weight: .bold, design: .serif)
        case .italic, .calligraphic: .system(size: size, design: .serif).italic()
        case .monospace: .system(size: size * 0.9, design: .monospaced)
        case .sansSerif: .system(size: size, design: .default)
        }
    }
}

private struct RadicalHookShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        let startY = rect.minY + rect.height * 0.56
        path.move(to: CGPoint(x: rect.minX, y: startY + 2))
        path.addLine(to: CGPoint(x: rect.minX + rect.width * 0.25, y: startY))
        path.addLine(to: CGPoint(x: rect.minX + rect.width * 0.52, y: rect.maxY - 1))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.minY + 0.6))
        return path
    }
}

private struct StretchDelimiter: View {
    let symbol: String
    let fontSize: CGFloat

    var body: some View {
        switch symbol {
        case "(", ")", "[", "]", "{", "}", "|", "‖", "⟨", "⟩":
            DelimiterShape(symbol: symbol)
                .stroke(Color.primary.opacity(0.9), style: StrokeStyle(lineWidth: 1.25, lineCap: .round, lineJoin: .round))
                .frame(width: symbol == "|" ? 3 : (symbol == "‖" ? 6 : max(6, fontSize * 0.42)))
                .padding(.vertical, 1)
        default:
            Text(verbatim: symbol).font(.system(size: fontSize, design: .serif))
        }
    }
}

private struct DelimiterShape: Shape {
    let symbol: String

    func path(in rect: CGRect) -> Path {
        var p = Path()
        let w = rect.width, h = rect.height
        switch symbol {
        case "(":
            p.move(to: CGPoint(x: w * 0.85, y: 0)); p.addQuadCurve(to: CGPoint(x: w * 0.85, y: h), control: CGPoint(x: -w * 0.15, y: h * 0.5))
        case ")":
            p.move(to: CGPoint(x: w * 0.15, y: 0)); p.addQuadCurve(to: CGPoint(x: w * 0.15, y: h), control: CGPoint(x: w * 1.15, y: h * 0.5))
        case "[":
            p.addLines([CGPoint(x: w * 0.9, y: 0), CGPoint(x: w * 0.25, y: 0), CGPoint(x: w * 0.25, y: h), CGPoint(x: w * 0.9, y: h)])
        case "]":
            p.addLines([CGPoint(x: w * 0.1, y: 0), CGPoint(x: w * 0.75, y: 0), CGPoint(x: w * 0.75, y: h), CGPoint(x: w * 0.1, y: h)])
        case "{":
            p.move(to: CGPoint(x: w * 0.9, y: 0))
            p.addCurve(to: CGPoint(x: w * 0.15, y: h * 0.5), control1: CGPoint(x: w * 0.35, y: h * 0.05), control2: CGPoint(x: w * 0.65, y: h * 0.45))
            p.addCurve(to: CGPoint(x: w * 0.9, y: h), control1: CGPoint(x: w * 0.65, y: h * 0.55), control2: CGPoint(x: w * 0.35, y: h * 0.95))
        case "}":
            p.move(to: CGPoint(x: w * 0.1, y: 0))
            p.addCurve(to: CGPoint(x: w * 0.85, y: h * 0.5), control1: CGPoint(x: w * 0.65, y: h * 0.05), control2: CGPoint(x: w * 0.35, y: h * 0.45))
            p.addCurve(to: CGPoint(x: w * 0.1, y: h), control1: CGPoint(x: w * 0.35, y: h * 0.55), control2: CGPoint(x: w * 0.65, y: h * 0.95))
        case "|":
            p.addLines([CGPoint(x: w * 0.5, y: 0), CGPoint(x: w * 0.5, y: h)])
        case "‖":
            p.addLines([CGPoint(x: w * 0.28, y: 0), CGPoint(x: w * 0.28, y: h)])
            p.move(to: CGPoint(x: w * 0.72, y: 0)); p.addLine(to: CGPoint(x: w * 0.72, y: h))
        case "⟨":
            p.addLines([CGPoint(x: w * 0.85, y: 0), CGPoint(x: w * 0.15, y: h * 0.5), CGPoint(x: w * 0.85, y: h)])
        case "⟩":
            p.addLines([CGPoint(x: w * 0.15, y: 0), CGPoint(x: w * 0.85, y: h * 0.5), CGPoint(x: w * 0.15, y: h)])
        default: break
        }
        return p
    }
}
