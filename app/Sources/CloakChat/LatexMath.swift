import Foundation

/// Pure-Swift LaTeX math splitter, recursive-descent AST parser, and inline run formatter.
public enum LatexMath {
    public enum InlinePart: Equatable, Sendable { case markdown(String), math(String, display: Bool) }
    public enum TextStyle: Equatable, Sendable { case roman, bold, italic, calligraphic, blackboard, monospace, sansSerif }
    public enum Accent: Equatable, Sendable { case hat, bar, vec, dot, ddot, tilde, underline }
    public enum MatrixKind: Equatable, Sendable { case plain, paren, bracket, brace, pipe, doublePipe, cases, aligned, gathered }
    public enum InlineRole: Equatable, Sendable { case normal, sub, sup }

    public indirect enum Node: Equatable, Sendable {
        case symbol(String, italic: Bool), binaryOp(String), relation(String), bigOp(String, limits: Bool)
        case text(String, style: TextStyle), script(base: Node, sub: [Node]?, sup: [Node]?, stacked: Bool)
        case fraction(numerator: [Node], denominator: [Node], hasBar: Bool), radical(index: [Node]?, radicand: [Node])
        case accent(Accent, body: [Node]), delimited(left: String, right: String, body: [Node])
        case matrix(kind: MatrixKind, rows: [[[Node]]]), space(Double), group([Node])
    }

    public struct InlineRun: Equatable, Sendable {
        public var text: String, italic: Bool, bold: Bool, monospaced: Bool, role: InlineRole
        public init(text: String, italic: Bool = false, bold: Bool = false, monospaced: Bool = false, role: InlineRole = .normal) {
            self.text = text; self.italic = italic; self.bold = bold; self.monospaced = monospaced; self.role = role
        }
    }

    // MARK: - Inline Splitter

    public static func splitInline(_ text: String) -> [InlinePart] {
        var parts: [InlinePart] = [], buf = "", i = 0; let chars = Array(text), count = chars.count
        func flush() { guard !buf.isEmpty else { return }; parts.append(.markdown(buf)); buf = "" }
        while i < count {
            if chars[i] == "`" {
                var ticks = 0; while i + ticks < count, chars[i + ticks] == "`" { ticks += 1 }
                let end = findClosingBackticks(chars, from: i + ticks, tickCount: ticks).map { $0 + ticks } ?? (i + ticks)
                buf.append(contentsOf: chars[i..<end]); i = end; continue
            }
            if chars[i] == "\\", i + 1 < count {
                let next = chars[i + 1]
                if (next == "(" || next == "["), let close = findDelim(chars, from: i + 2, first: "\\", second: next == "(" ? ")" : "]") {
                    let inner = String(chars[(i + 2)..<close]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if !inner.isEmpty { flush(); parts.append(.math(inner, display: next == "[")); i = close + 2; continue }
                } else if next == "$" { buf.append("\\$"); i += 2; continue }
            }
            if chars[i] == "$" {
                if i + 1 < count, chars[i + 1] == "$" {
                    if let close = findDelim(chars, from: i + 2, first: "$", second: "$") {
                        let inner = String(chars[(i + 2)..<close]).trimmingCharacters(in: .whitespacesAndNewlines)
                        if !inner.isEmpty { flush(); parts.append(.math(inner, display: true)); i = close + 2; continue }
                    }
                } else if let close = findSingleDollar(chars, open: i) {
                    flush(); parts.append(.math(String(chars[(i + 1)..<close]), display: false)); i = close + 1; continue
                }
            }
            buf.append(chars[i]); i += 1
        }
        flush(); return parts
    }

    private static func findClosingBackticks(_ chars: [Character], from start: Int, tickCount: Int) -> Int? {
        var i = start
        while i < chars.count {
            if chars[i] == "`" { var r = 0; while i + r < chars.count, chars[i + r] == "`" { r += 1 }; if r == tickCount { return i }; i += r } else { i += 1 }
        }
        return nil
    }

    private static func findDelim(_ chars: [Character], from start: Int, first: Character, second: Character) -> Int? {
        var i = start
        while i + 1 < chars.count {
            if chars[i] == first, chars[i + 1] == second { return i }
            i += chars[i] == "\\" ? 2 : 1
        }
        return nil
    }

    private static func findSingleDollar(_ chars: [Character], open: Int) -> Int? {
        let count = chars.count; guard open + 1 < count else { return nil }
        let first = chars[open + 1]; guard !first.isWhitespace, first != "$", !first.isNewline else { return nil }
        if open > 0, chars[open - 1].isLetter || chars[open - 1].isNumber { return nil }
        var i = open + 1
        while i < count {
            let c = chars[i]; if c.isNewline || c == "`" { return nil }; if c == "\\" { i += 2; continue }
            if c == "$" {
                guard !chars[i - 1].isWhitespace, !(i + 1 < count && ((chars[i + 1].isASCII && chars[i + 1].isNumber) || chars[i + 1] == "$")) else { return nil }
                let inner = chars[(open + 1)..<i]
                if first.isASCII && first.isNumber {
                    guard inner.contains(where: { "\\^_=<>".contains($0) }),
                          String(inner).range(of: #"\b(and|or|to|for|with|the|is|are|of|per)\b"#, options: [.regularExpression, .caseInsensitive]) == nil else { return nil }
                }
                return i
            }
            i += 1
        }
        return nil
    }

    // MARK: - LaTeX AST Parser

    public static let maxNestingDepth = 40

    public static func parse(_ source: String) -> [Node] { var p = Parser(source); return p.parseTopLevel() }

    private struct Parser {
        private let source: String; private let chars: [Character]; private var index = 0
        private var depth = 0; private var overflowed = false
        init(_ source: String) { self.source = source; self.chars = Array(source) }
        private var isAtEnd: Bool { index >= chars.count }
        private func peek(_ offset: Int = 0) -> Character? { let p = index + offset; return p < chars.count ? chars[p] : nil }
        @discardableResult private mutating func advance() -> Character { let c = chars[index]; index += 1; return c }
        private mutating func skipWS() { while let c = peek(), c.isWhitespace { index += 1 } }

        mutating func parseTopLevel() -> [Node] {
            var lines: [[Node]] = []
            while !isAtEnd && !overflowed {
                lines.append(parseExpression(stoppingAt: ["\\\\"])); skipWS()
                if peek() == "\\", peek(1) == "\\" { advance(); advance(); _ = parseOptionalBracketGroup() } else { break }
            }
            if overflowed { return [.text(source, style: .roman)] }
            let nonEmpty = lines.filter { !$0.isEmpty }
            return nonEmpty.count > 1 ? [.matrix(kind: .gathered, rows: nonEmpty.map { [$0] })] : (nonEmpty.first ?? [])
        }

        mutating func parseExpression(stoppingAt stops: Set<String>) -> [Node] {
            guard !overflowed else { return [] }; depth += 1; defer { depth -= 1 }
            if depth > LatexMath.maxNestingDepth { overflowed = true; index = chars.count; return [] }
            var nodes: [Node] = []
            while !isAtEnd && !overflowed {
                skipWS(); guard let c = peek() else { break }
                if (c == "}" && stops.contains("}")) || (c == "&" && stops.contains("&")) || (c == "]" && stops.contains("]")) { break }
                if c == "\\", peek(1) == "\\", stops.contains("\\\\") { break }
                if c == "\\", stops.contains("\\right") || stops.contains("\\end") {
                    let saved = index; let cmd = readCommandName(); index = saved; if stops.contains("\\" + cmd) { break }
                }
                if let atom = parseAtom() { nodes.append(parseScripts(on: atom)) }
            }
            return nodes
        }

        private mutating func parseAtom() -> Node? {
            skipWS(); guard let c = peek() else { return nil }
            switch c {
            case "{": advance(); let inner = parseExpression(stoppingAt: ["}"]); if peek() == "}" { advance() }; return inner.count == 1 ? inner[0] : .group(inner)
            case "}": advance(); return nil
            case "\\": return parseCommand()
            case "^", "_": return .symbol("", italic: false)
            case "+": advance(); return .binaryOp("+")
            case "-": advance(); return .binaryOp("−")
            case "=", "<", ">": return .relation(String(advance()))
            case "'": advance(); return .symbol("′", italic: false)
            case "~": advance(); return .space(4)
            case "&": advance(); return .space(8)
            default: advance(); return .symbol(String(c), italic: c.isASCII && c.isLetter)
            }
        }

        private mutating func parseScripts(on base: Node) -> Node {
            var sub: [Node]?, sup: [Node]?, forceStacked = false, forceInline = false
            while true {
                skipWS(); guard let c = peek() else { break }
                if c == "_" { advance(); sub = parseGroupOrAtom() }
                else if c == "^" { advance(); sup = parseGroupOrAtom() }
                else if c == "\\" {
                    let saved = index; let cmd = readCommandName()
                    if cmd == "limits" { forceStacked = true } else if cmd == "nolimits" { forceInline = true } else { index = saved; break }
                } else { break }
            }
            guard sub != nil || sup != nil else { return base }
            let defaultStacked: Bool = if case .bigOp(_, let limits) = base { limits } else { false }
            return .script(base: base, sub: sub, sup: sup, stacked: forceStacked || (defaultStacked && !forceInline))
        }

        private mutating func parseGroupOrAtom() -> [Node] {
            guard !overflowed else { return [] }; depth += 1; defer { depth -= 1 }
            if depth > LatexMath.maxNestingDepth { overflowed = true; index = chars.count; return [] }
            skipWS(); guard let c = peek() else { return [] }
            if c == "{" { advance(); let inner = parseExpression(stoppingAt: ["}"]); if peek() == "}" { advance() }; return inner }
            return parseAtom().map { [$0] } ?? []
        }

        private mutating func parseOptionalBracketGroup() -> [Node]? {
            skipWS(); guard peek() == "[" else { return nil }
            advance(); let inner = parseExpression(stoppingAt: ["]"]); if peek() == "]" { advance() }; return inner
        }

        private mutating func readRawBraceText() -> String {
            skipWS(); guard peek() == "{" else { return isAtEnd ? "" : String(advance()) }
            advance(); var depth = 1, out = ""
            while !isAtEnd, depth > 0 {
                let c = advance()
                if c == "\\" && !isAtEnd { let n = advance(); if "{}%_&#$".contains(n) { out.append(n) } else { out.append("\\"); out.append(n) } }
                else if c == "{" { depth += 1; out.append(c) } else if c == "}" { depth -= 1; if depth > 0 { out.append(c) } } else { out.append(c) }
            }
            return out
        }

        private mutating func readCommandName() -> String {
            guard peek() == "\\" else { return "" }; advance(); guard let first = peek() else { return "" }
            if !first.isLetter { return String(advance()) }
            var name = ""; while let c = peek(), c.isLetter { name.append(advance()) }; return name
        }

        private mutating func readDelimiter() -> String {
            skipWS(); guard let c = peek() else { return "" }
            if c == "." { advance(); return "" }
            if c == "\\" {
                let cmd = readCommandName()
                switch cmd {
                case "{", "}": return cmd; case "|", "Vert", "lVert", "rVert": return "‖"; case "vert", "lvert", "rvert": return "|"
                case "langle": return "⟨"; case "rangle": return "⟩"; case "lfloor": return "⌊"; case "rfloor": return "⌋"; case "lceil": return "⌈"; case "rceil": return "⌉"
                default: return LatexMath.symbols[cmd] ?? cmd
                }
            }
            return String(advance())
        }

        private mutating func parseCommand() -> Node? {
            let cmd = readCommandName(); guard !cmd.isEmpty else { return nil }
            switch cmd {
            case "frac", "dfrac", "tfrac", "cfrac": return .fraction(numerator: parseGroupOrAtom(), denominator: parseGroupOrAtom(), hasBar: true)
            case "binom", "dbinom", "tbinom": return .delimited(left: "(", right: ")", body: [.fraction(numerator: parseGroupOrAtom(), denominator: parseGroupOrAtom(), hasBar: false)])
            case "sqrt": return .radical(index: parseOptionalBracketGroup(), radicand: parseGroupOrAtom())
            case "hat", "widehat": return .accent(.hat, body: parseGroupOrAtom())
            case "bar", "overline": return .accent(.bar, body: parseGroupOrAtom())
            case "vec", "overrightarrow": return .accent(.vec, body: parseGroupOrAtom())
            case "dot": return .accent(.dot, body: parseGroupOrAtom())
            case "ddot": return .accent(.ddot, body: parseGroupOrAtom())
            case "tilde", "widetilde": return .accent(.tilde, body: parseGroupOrAtom())
            case "underline": return .accent(.underline, body: parseGroupOrAtom())
            case "text", "textrm", "mbox", "hbox", "mathrm", "operatorname": return .text(readRawBraceText(), style: .roman)
            case "mathbf", "textbf", "bm", "boldsymbol": return .text(renderPlain(parseGroupOrAtom()), style: .bold)
            case "mathit", "textit": return .text(renderPlain(parseGroupOrAtom()), style: .italic)
            case "mathcal", "mathscr": return .text(renderPlain(parseGroupOrAtom()), style: .calligraphic)
            case "mathbb": return .text(mapBlackboard(readRawBraceText()), style: .blackboard)
            case "mathsf": return .text(renderPlain(parseGroupOrAtom()), style: .sansSerif)
            case "mathtt", "texttt": return .text(readRawBraceText(), style: .monospace)
            case "left":
                let leftDelim = readDelimiter(), body = parseExpression(stoppingAt: ["\\right"]); var rightDelim = ""
                if peek() == "\\" { let saved = index; if readCommandName() == "right" { rightDelim = readDelimiter() } else { index = saved } }
                return .delimited(left: leftDelim, right: rightDelim, body: body)
            case "right": _ = readDelimiter(); return nil
            case "big", "Big", "bigg", "Bigg", "bigl", "bigr", "Bigl", "Bigr", "biggl", "biggr", "Biggl", "Biggr": return .symbol(readDelimiter(), italic: false)
            case "begin": return parseEnvironment(readRawBraceText())
            case "end": _ = readRawBraceText(); return nil
            case ",": return .space(3); case ":": return .space(4); case ";", " ": return .space(5); case "!": return .space(-2)
            case "quad": return .space(14); case "qquad": return .space(24); case "\\": return .space(8)
            case "displaystyle", "textstyle", "scriptstyle", "scriptscriptstyle", "limits", "nolimits", "notag", "nonumber": return nil
            case "tag": return .text("  (\(readRawBraceText()))", style: .roman)
            case "{", "}", "%", "_", "#", "$", "&": return .symbol(cmd, italic: false)
            default:
                if let op = LatexMath.bigOperators[cmd] { return .bigOp(op.symbol, limits: op.limits) }
                if let bin = LatexMath.binaryOperators[cmd] { return .binaryOp(bin) }
                if let rel = LatexMath.relations[cmd] { return .relation(rel) }
                if let sym = LatexMath.symbols[cmd] { return .symbol(sym, italic: LatexMath.italicGreek.contains(cmd)) }
                return .text(cmd, style: .roman)
            }
        }

        private mutating func parseEnvironment(_ name: String) -> Node {
            let kind: MatrixKind = switch name {
            case "pmatrix": .paren; case "bmatrix": .bracket; case "Bmatrix": .brace; case "vmatrix": .pipe; case "Vmatrix": .doublePipe
            case "cases", "dcases": .cases; case "aligned", "align", "align*", "eqnarray", "eqnarray*", "split": .aligned
            case "gathered", "gather", "gather*", "multline", "multline*": .gathered; default: .plain
            }
            var rows: [[[Node]]] = [], currentRow: [[Node]] = []
            while !isAtEnd {
                currentRow.append(parseExpression(stoppingAt: ["&", "\\\\", "\\end"])); skipWS()
                if peek() == "&" { advance(); continue }
                if peek() == "\\", peek(1) == "\\" { advance(); advance(); _ = parseOptionalBracketGroup(); rows.append(currentRow); currentRow = []; continue }
                if peek() == "\\" { let saved = index; if readCommandName() == "end" { _ = readRawBraceText() } else { index = saved } }
                break
            }
            if !currentRow.isEmpty && !(currentRow.count == 1 && currentRow[0].isEmpty) { rows.append(currentRow) }
            return (name == "equation" || name == "equation*") && rows.count == 1 && rows[0].count == 1 ? .group(rows[0][0]) : .matrix(kind: kind, rows: rows)
        }

        private func renderPlain(_ nodes: [Node]) -> String { LatexMath.inlineRuns(from: nodes).map(\.text).joined() }
        private func mapBlackboard(_ raw: String) -> String {
            let m: [Character: String] = ["C": "ℂ", "H": "ℍ", "N": "ℕ", "P": "ℙ", "Q": "ℚ", "R": "ℝ", "Z": "ℤ"]
            return raw.map { m[$0] ?? String($0) }.joined()
        }
    }

    // MARK: - Inline Attributed Runs

    public static func inlineRuns(_ source: String) -> [InlineRun] { inlineRuns(from: parse(source)) }

    public static func inlineRuns(from nodes: [Node], role: InlineRole = .normal) -> [InlineRun] { inlineRuns(from: nodes, role: role, depth: 0) }
    private static func inlineRuns(from nodes: [Node], role: InlineRole, depth: Int) -> [InlineRun] {
        guard depth <= maxNestingDepth else { return [InlineRun(text: "…", role: role)] }
        var out: [InlineRun] = []
        func appendRun(_ text: String, italic: Bool = false, bold: Bool = false, monospaced: Bool = false, role: InlineRole = role) {
            guard !text.isEmpty else { return }
            if let last = out.last, last.italic == italic, last.bold == bold, last.monospaced == monospaced, last.role == role { out[out.count - 1].text += text }
            else { out.append(InlineRun(text: text, italic: italic, bold: bold, monospaced: monospaced, role: role)) }
        }
        let next = depth + 1
        for node in nodes {
            switch node {
            case .symbol(let s, let italic): appendRun(s, italic: italic)
            case .binaryOp(let op): appendRun(role == .normal ? " \(op) " : op)
            case .relation(let rel): appendRun(role == .normal ? " \(rel) " : rel)
            case .bigOp(let op, _): appendRun(op)
            case .text(let s, let style): appendRun(s, italic: style == .italic || style == .calligraphic, bold: style == .bold, monospaced: style == .monospace)
            case .script(let base, let sub, let sup, _):
                out += inlineRuns(from: [base], role: role, depth: next)
                if let sub, !sub.isEmpty { out += inlineRuns(from: sub, role: .sub, depth: next) }
                if let sup, !sup.isEmpty { out += inlineRuns(from: sup, role: .sup, depth: next) }
            case .fraction(let num, let den, let hasBar):
                let numRuns = inlineRuns(from: num, role: role, depth: next), denRuns = inlineRuns(from: den, role: role, depth: next)
                if hasBar, let pretty = commonFraction(numRuns.map(\.text).joined(), denRuns.map(\.text).joined()) { appendRun(pretty) } else {
                    if num.count > 1 && hasBar { appendRun("(") }; out += numRuns; if num.count > 1 && hasBar { appendRun(")") }
                    appendRun(hasBar ? "/" : " choose ")
                    if den.count > 1 && hasBar { appendRun("(") }; out += denRuns; if den.count > 1 && hasBar { appendRun(")") }
                }
            case .radical(let idx, let body):
                if let idx, !idx.isEmpty { out += inlineRuns(from: idx, role: .sup, depth: next) }
                appendRun("√("); out += inlineRuns(from: body, role: role, depth: next); appendRun(")")
            case .accent(let kind, let body):
                let comb: String = switch kind { case .hat: "\u{0302}"; case .bar: "\u{0304}"; case .vec: "\u{20D7}"; case .dot: "\u{0307}"; case .ddot: "\u{0308}"; case .tilde: "\u{0303}"; case .underline: "\u{0332}" }
                var inner = inlineRuns(from: body, role: role, depth: next); if !inner.isEmpty { inner[inner.count - 1].text += comb }; out += inner
            case .delimited(let l, let r, let body):
                if !l.isEmpty { appendRun(l) }; out += inlineRuns(from: body, role: role, depth: next); if !r.isEmpty { appendRun(r) }
            case .matrix(let kind, let rows):
                let (open, close): (String, String) = switch kind {
                case .paren: ("(", ")"); case .bracket: ("[", "]"); case .brace: ("{", "}")
                case .cases: ("{", ""); case .pipe: ("|", "|"); case .doublePipe: ("‖", "‖"); default: ("", "")
                }
                if !open.isEmpty { appendRun(open) }
                for (rIdx, row) in rows.enumerated() {
                    if rIdx > 0 { appendRun("; ") }
                    for (cIdx, cell) in row.enumerated() { if cIdx > 0 { appendRun(", ") }; out += inlineRuns(from: cell, role: role, depth: next) }
                }
                if !close.isEmpty { appendRun(close) }
            case .space(let w): if w > 0 { appendRun(" ") }
            case .group(let inner): out += inlineRuns(from: inner, role: role, depth: next)
            }
        }
        return out
    }

    private static func commonFraction(_ num: String, _ den: String) -> String? {
        switch (num.trimmingCharacters(in: .whitespaces), den.trimmingCharacters(in: .whitespaces)) {
        case ("1", "2"): "½"; case ("1", "3"): "⅓"; case ("2", "3"): "⅔"; case ("1", "4"): "¼"; case ("3", "4"): "¾"; default: nil
        }
    }

    // MARK: - Symbol Tables

    private static let italicGreek: Set<String> = [
        "alpha", "beta", "gamma", "delta", "epsilon", "varepsilon", "zeta", "eta", "theta", "vartheta", "iota", "kappa", "lambda", "mu", "nu",
        "xi", "pi", "varpi", "rho", "varrho", "sigma", "varsigma", "tau", "upsilon", "phi", "varphi", "chi", "psi", "omega", "ell",
    ]
    private static let bigOperators: [String: (symbol: String, limits: Bool)] = [
        "sum": ("∑", true), "prod": ("∏", true), "coprod": ("∐", true), "int": ("∫", false), "iint": ("∬", false), "iiint": ("∭", false), "oint": ("∮", false),
        "bigcup": ("⋃", true), "bigcap": ("⋂", true), "bigoplus": ("⨁", true), "bigotimes": ("⨂", true), "lim": ("lim", true), "limsup": ("lim sup", true),
        "liminf": ("lim inf", true), "sup": ("sup", true), "inf": ("inf", true), "max": ("max", true), "min": ("min", true), "det": ("det", true), "argmin": ("arg min", true), "argmax": ("arg max", true),
    ]
    private static let binaryOperators: [String: String] = [
        "pm": "±", "mp": "∓", "times": "×", "cdot": "·", "div": "÷", "ast": "∗", "star": "⋆", "circ": "∘", "bullet": "•", "oplus": "⊕", "ominus": "⊖",
        "otimes": "⊗", "oslash": "⊘", "odot": "⊙", "wedge": "∧", "land": "∧", "vee": "∨", "lor": "∨", "cap": "∩", "cup": "∪", "setminus": "∖", "dagger": "†", "ddagger": "‡",
    ]
    private static let relations: [String: String] = [
        "leq": "≤", "le": "≤", "geq": "≥", "ge": "≥", "neq": "≠", "ne": "≠", "approx": "≈", "equiv": "≡", "propto": "∝", "sim": "∼", "simeq": "≃", "cong": "≅",
        "ll": "≪", "gg": "≫", "in": "∈", "notin": "∉", "ni": "∋", "subset": "⊂", "subseteq": "⊆", "supset": "⊃", "supseteq": "⊇", "to": "→", "rightarrow": "→",
        "leftarrow": "←", "leftrightarrow": "↔", "Rightarrow": "⇒", "Leftarrow": "⇐", "Leftrightarrow": "⇔", "implies": "⇒", "iff": "⇔", "mapsto": "↦", "perp": "⊥",
        "parallel": "∥", "mid": "∣", "vdash": "⊢", "models": "⊨", "triangleq": "≜", "coloneqq": "≔",
    ]
    private static let symbols: [String: String] = [
        "alpha": "α", "beta": "β", "gamma": "γ", "delta": "δ", "epsilon": "ϵ", "varepsilon": "ε", "zeta": "ζ", "eta": "η", "theta": "θ", "vartheta": "ϑ", "iota": "ι", "kappa": "κ",
        "lambda": "λ", "mu": "μ", "nu": "ν", "xi": "ξ", "pi": "π", "varpi": "ϖ", "rho": "ρ", "varrho": "ϱ", "sigma": "σ", "varsigma": "ς", "tau": "τ", "upsilon": "υ",
        "phi": "ϕ", "varphi": "φ", "chi": "χ", "psi": "ψ", "omega": "ω", "Gamma": "Γ", "Delta": "Δ", "Theta": "Θ", "Lambda": "Λ", "Xi": "Ξ", "Pi": "Π", "Sigma": "Σ", "Upsilon": "Υ",
        "Phi": "Φ", "Psi": "Ψ", "Omega": "Ω", "partial": "∂", "nabla": "∇", "hbar": "ℏ", "hslash": "ℏ", "infty": "∞", "ell": "ℓ", "aleph": "ℵ", "wp": "℘", "emptyset": "∅",
        "varnothing": "∅", "forall": "∀", "exists": "∃", "nexists": "∄", "neg": "¬", "lnot": "¬", "angle": "∠", "triangle": "△", "square": "□", "Box": "□", "Diamond": "◇",
        "prime": "′", "deg": "°", "degree": "°", "AA": "Å", "cdots": "⋯", "ldots": "…", "dots": "…", "vdots": "⋮", "ddots": "⋱", "langle": "⟨", "rangle": "⟩",
        "lfloor": "⌊", "rfloor": "⌋", "lceil": "⌈", "rceil": "⌉", "vert": "|", "lvert": "|", "rvert": "|", "Vert": "‖", "lVert": "‖", "rVert": "‖", "therefore": "∴", "because": "∵", "checkmark": "✓",
    ]
}
