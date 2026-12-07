import Foundation

public enum Markdown {
    public indirect enum Block<Inline> {
        case paragraph(Inline)
        case heading(level: Int, Inline)
        case code(String)
        case math(String)
        case list([Item<Inline>])
        case quote([Block<Inline>])
        case rule
        case table(header: [Inline], rows: [[Inline]])
    }

    public struct Item<Inline> {
        public var depth: Int
        public var number: Int?
        public var text: Inline
        public init(depth: Int, number: Int?, text: Inline) { self.depth = depth; self.number = number; self.text = text }
    }

    static let quoteDepth = 3

    public static func blocks(_ text: String) -> [Block<String>] {
        blocks(text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)[...], quotes: 0)
    }

    private static func blocks(_ lines: ArraySlice<Substring>, quotes: Int) -> [Block<String>] {
        var blocks: [Block<String>] = [], paragraph: [Substring] = [], index = lines.startIndex
        func endParagraph() {
            guard !paragraph.isEmpty else { return }
            blocks.append(.paragraph(paragraph.joined(separator: "\n"))); paragraph = []
        }

        while index < lines.endIndex {
            let line = lines[index]
            if isBlank(line) {
                endParagraph(); index += 1
            } else if let fence = Fence(line) {
                endParagraph(); var code: [Substring] = []; index += 1
                while index < lines.endIndex, !fence.isClosed(by: lines[index]) {
                    code.append(dropIndent(lines[index], upTo: fence.indent)); index += 1
                }
                blocks.append(.code(code.joined(separator: "\n"))); index += 1
            } else if let math = parseMathBlock(lines, from: &index) {
                endParagraph(); blocks.append(.math(math))
            } else if let heading = heading(line) {
                endParagraph(); blocks.append(heading); index += 1
            } else if isRule(line) {
                endParagraph(); blocks.append(.rule); index += 1
            } else if quotes < quoteDepth, let first = quoted(line) {
                endParagraph(); var quote = [first]; index += 1
                while index < lines.endIndex, let next = quoted(lines[index]) { quote.append(next); index += 1 }
                blocks.append(.quote(Self.blocks(quote[...], quotes: quotes + 1)))
            } else if index + 1 < lines.endIndex, let header = cells(line), let width = delimiterWidth(lines[index + 1]), header.count == width {
                endParagraph(); let start = index; index += 2; var rows: [[String]] = []
                while index < lines.endIndex, !isBlank(lines[index]), let row = cells(lines[index]) { rows.append(row); index += 1 }
                if rows.allSatisfy({ $0.count <= width }) {
                    blocks.append(.table(header: header, rows: rows.map { $0 + Array(repeating: "", count: width - $0.count) }))
                } else {
                    blocks.append(.paragraph(lines[start..<index].joined(separator: "\n")))
                }
            } else if let marker = Marker(line), paragraph.isEmpty || marker.canInterruptParagraph {
                endParagraph(); blocks.append(.list(list(lines, from: &index, first: marker)))
            } else {
                paragraph.append(line); index += 1
            }
        }
        endParagraph()
        return blocks
    }

    private static func list(_ lines: ArraySlice<Substring>, from index: inout Int, first: Marker) -> [Item<String>] {
        let base = first.indent, numbered = first.number != nil
        var items: [Item<String>] = [], count = 0, sublist: (numbered: Bool, start: Int, count: Int)?, blank = false
        while index < lines.endIndex {
            let line = lines[index]
            if isBlank(line) { blank = true; index += 1; continue }
            if !isRule(line), let marker = Marker(line) {
                if marker.indent <= base + 1 {
                    guard (marker.number != nil) == numbered else { break }
                    items.append(Item(depth: 0, number: first.number.map { $0 + count }, text: String(marker.text)))
                    count += 1; sublist = nil
                } else {
                    let subNum = marker.number != nil
                    let run = sublist.flatMap { $0.numbered == subNum ? $0 : nil } ?? (numbered: subNum, start: marker.number ?? 1, count: 0)
                    items.append(Item(depth: 1, number: subNum ? run.start + run.count : nil, text: String(marker.text)))
                    sublist = (subNum, run.start, run.count + 1)
                }
                blank = false; index += 1; continue
            }
            guard indent(of: line) > base, Fence(line) == nil, !items.isEmpty else { break }
            items[items.count - 1].text += (blank ? "\n\n" : "\n") + dropIndent(line, upTo: .max)
            blank = false; index += 1
        }
        return items
    }

    private static func isBlank(_ line: Substring) -> Bool { line.allSatisfy { $0 == " " || $0 == "\t" } }

    private static func indent(of line: Substring) -> Int {
        var width = 0
        for ch in line {
            if ch == " " { width += 1 } else if ch == "\t" { width += 4 } else { break }
        }
        return width
    }

    private static func dropIndent(_ line: Substring, upTo limit: Int) -> Substring {
        var width = 0, rest = line
        while let first = rest.first, first == " " || first == "\t", width < limit {
            width += first == "\t" ? 4 : 1; rest = rest.dropFirst()
        }
        return rest
    }

    private static func trimmed(_ text: Substring) -> Substring {
        let isText: (Character) -> Bool = { $0 != " " && $0 != "\t" }
        guard let start = text.firstIndex(where: isText), let end = text.lastIndex(where: isText) else { return "" }
        return text[start...end]
    }

    private static func heading(_ line: Substring) -> Block<String>? {
        let rest = dropIndent(line, upTo: 3)
        let level = rest.prefix { $0 == "#" }.count
        guard (1...6).contains(level) else { return nil }
        let after = rest.dropFirst(level)
        guard after.isEmpty || after.first == " " || after.first == "\t" else { return nil }
        var text = trimmed(after)
        let open = text.reversed().drop { $0 == "#" }
        if open.isEmpty { text = "" }
        else if open.count < text.count, open.first == " " || open.first == "\t" { text = trimmed(text.prefix(open.count)) }
        return .heading(level: level, String(text))
    }

    private static func isRule(_ line: Substring) -> Bool {
        let marks = dropIndent(line, upTo: 3).filter { $0 != " " && $0 != "\t" }
        guard let mark = marks.first, "-*_".contains(mark) else { return false }
        return marks.count >= 3 && marks.allSatisfy { $0 == mark } && indent(of: line) <= 3
    }

    private static func quoted(_ line: Substring) -> Substring? {
        let rest = dropIndent(line, upTo: 3)
        guard rest.first == ">" else { return nil }
        let inner = rest.dropFirst()
        return inner.first == " " ? inner.dropFirst() : inner
    }

    private static func cells(_ line: Substring) -> [String]? {
        var cells: [String] = [], cell = "", escaped = false, pipes = 0
        let row = trimmed(line)
        for ch in row {
            if escaped { cell.append(ch == "|" ? "|" : "\\\(ch)"); escaped = false }
            else if ch == "\\" { escaped = true }
            else if ch == "|" { cells.append(cell); cell = ""; pipes += 1 }
            else { cell.append(ch) }
        }
        if escaped { cell.append("\\") }
        cells.append(cell)
        guard pipes > 0 else { return nil }
        if row.first == "|" { cells.removeFirst() }
        if row.last == "|", row.dropLast().last != "\\" { cells.removeLast() }
        return cells.map { String(trimmed($0[...])) }
    }

    private static func delimiterWidth(_ line: Substring) -> Int? {
        guard let cells = cells(line), !cells.isEmpty else { return nil }
        let ok = cells.allSatisfy { cell in
            var d = cell[...]
            if d.first == ":" { d = d.dropFirst() }
            if d.last == ":" { d = d.dropLast() }
            return !d.isEmpty && d.allSatisfy { $0 == "-" }
        }
        return ok ? cells.count : nil
    }

    private static func parseDelimitedMath(
        open: String, close: String, allowEmptySingleLine: Bool,
        lines: ArraySlice<Substring>, from index: inout Int
    ) -> String? {
        let line = trimmed(lines[index])
        guard line.hasPrefix(open) else { return nil }
        let afterOpen = trimmed(line.dropFirst(open.count))
        if (allowEmptySingleLine || !afterOpen.isEmpty), afterOpen.hasSuffix(close) {
            index += 1
            return String(trimmed(afterOpen.dropLast(close.count)))
        }
        var body: [String] = afterOpen.isEmpty ? [] : [String(afterOpen)]
        index += 1
        while index < lines.endIndex {
            let current = trimmed(lines[index])
            if current == close { index += 1; break }
            if current.hasSuffix(close) {
                let prefix = trimmed(current.dropLast(close.count))
                if !prefix.isEmpty { body.append(String(prefix)) }
                index += 1; break
            }
            body.append(String(lines[index])); index += 1
        }
        return body.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func parseMathBlock(_ lines: ArraySlice<Substring>, from index: inout Int) -> String? {
        if let m = parseDelimitedMath(open: "\\[", close: "\\]", allowEmptySingleLine: true, lines: lines, from: &index) { return m }
        if let m = parseDelimitedMath(open: "$$", close: "$$", allowEmptySingleLine: false, lines: lines, from: &index) { return m }
        let line = trimmed(lines[index])
        let displayEnvs = ["equation", "equation*", "align", "align*", "aligned", "gather", "gather*", "multline", "multline*", "eqnarray", "eqnarray*"]
        for env in displayEnvs where line.hasPrefix("\\begin{\(env)}") {
            let closeTag = "\\end{\(env)}"
            if line.contains(closeTag) { index += 1; return String(line) }
            var body = [String(lines[index])]; index += 1
            while index < lines.endIndex {
                body.append(String(lines[index]))
                let done = lines[index].contains(closeTag); index += 1
                if done { break }
            }
            return body.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return nil
    }

    private struct Fence {
        let mark: Character, length: Int, indent: Int
        init?(_ line: Substring) {
            let rest = Markdown.dropIndent(line, upTo: .max)
            guard let mark = rest.first, mark == "`" || mark == "~" else { return nil }
            let length = rest.prefix { $0 == mark }.count
            guard length >= 3, mark == "~" || !rest.dropFirst(length).contains("`") else { return nil }
            self.mark = mark; self.length = length; self.indent = Markdown.indent(of: line)
        }
        func isClosed(by line: Substring) -> Bool {
            let rest = Markdown.dropIndent(line, upTo: .max)
            let len = rest.prefix { $0 == mark }.count
            return len >= length && Markdown.isBlank(rest.dropFirst(len))
        }
    }

    private struct Marker {
        let indent: Int, number: Int?, text: Substring
        init?(_ line: Substring) {
            let rest = Markdown.dropIndent(line, upTo: .max)
            let after: Substring
            if let first = rest.first, "-*+".contains(first) { after = rest.dropFirst(); number = nil }
            else {
                let digits = rest.prefix(while: \.isASCII).prefix { $0.isNumber }
                guard (1...9).contains(digits.count), let d = rest.dropFirst(digits.count).first, d == "." || d == ")" else { return nil }
                after = rest.dropFirst(digits.count + 1); number = Int(digits)
            }
            guard after.isEmpty || after.first == " " || after.first == "\t" else { return nil }
            indent = Markdown.indent(of: line); text = Markdown.dropIndent(after, upTo: .max)
        }
        var canInterruptParagraph: Bool { (number == nil || number == 1) && !text.isEmpty }
    }
}

extension Markdown.Block {
    public func map<T>(_ transform: (Inline) throws -> T) rethrows -> Markdown.Block<T> {
        switch self {
        case .paragraph(let text): .paragraph(try transform(text))
        case .heading(let level, let text): .heading(level: level, try transform(text))
        case .code(let code): .code(code)
        case .math(let latex): .math(latex)
        case .list(let items): .list(try items.map { .init(depth: $0.depth, number: $0.number, text: try transform($0.text)) })
        case .quote(let blocks): .quote(try blocks.map { try $0.map(transform) })
        case .rule: .rule
        case .table(let header, let rows): .table(header: try header.map(transform), rows: try rows.map { try $0.map(transform) })
        }
    }
}

extension Markdown.Block: Equatable where Inline: Equatable {}
extension Markdown.Block: Sendable where Inline: Sendable {}
extension Markdown.Item: Equatable where Inline: Equatable {}
extension Markdown.Item: Sendable where Inline: Sendable {}
