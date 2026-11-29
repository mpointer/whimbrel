import Foundation

/// A summary that arrives with Markdown in it (headings, bullets, bold), split into blocks the note can draw as structure.
/// Plain text, which is what a summary is today, has no Markdown in it and is drawn as it is.
public enum WNoteMarkdown {
    public enum Block: Equatable, Sendable {
        case heading(level: Int, text: String)
        case paragraph(String)
        /// `depth` is 0 for a bullet at the margin and one more for each two spaces it is indented, at most 4.
        case bullet(String, depth: Int = 0)
        case numbered(Int, String)
    }

    /// Whether `text` has a line that starts like a heading, a bullet or a numbered item, or has bold or code marks.
    public static func looksLikeMarkdown(_ text: String) -> Bool {
        if text.contains("**") || text.contains("`") { return true }
        return text.split(whereSeparator: \.isNewline).contains { line in
            let t = line.drop { $0 == " " }
            return heading(String(t)) != nil || bullet(String(t)) != nil || numbered(String(t)) != nil
        }
    }

    private static func heading(_ line: String) -> (Int, String)? {
        let hashes = line.prefix { $0 == "#" }.count
        guard (1...6).contains(hashes), line.dropFirst(hashes).first == " " else { return nil }
        let text = line.dropFirst(hashes).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : (hashes, text)
    }

    private static func bullet(_ line: String) -> String? {
        guard let first = line.first, "-*\u{2022}".contains(first), line.dropFirst().first == " " else { return nil }
        let text = line.dropFirst(2).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : text
    }

    private static func numbered(_ line: String) -> (Int, String)? {
        let digits = line.prefix { $0.isNumber }
        guard !digits.isEmpty, digits.count <= 3, let n = Int(digits) else { return nil }
        let rest = line.dropFirst(digits.count)
        guard let mark = rest.first, ".)".contains(mark), rest.dropFirst().first == " " else { return nil }
        let text = rest.dropFirst(2).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : (n, text)
    }

    /// The blocks of `text`. Consecutive plain lines are one paragraph; a blank line ends it.
    public static func blocks(_ text: String) -> [Block] {
        var out: [Block] = []
        var para: [String] = []
        func flush() {
            if !para.isEmpty { out.append(.paragraph(para.joined(separator: " "))) }
            para = []
        }
        for raw in text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let expanded = raw.replacingOccurrences(of: "\u{09}", with: "  ")
            let indent = expanded.prefix { $0 == " " }.count
            let line = String(expanded.drop { $0 == " " }).trimmingCharacters(in: .whitespaces)
            if line.isEmpty { flush(); continue }
            if let (level, t) = heading(line) { flush(); out.append(.heading(level: level, text: t)) }
            else if let t = bullet(line) { flush(); out.append(.bullet(t, depth: min(indent / 2, 4))) }
            else if let (n, t) = numbered(line) { flush(); out.append(.numbered(n, t)) }
            else { para.append(line) }
        }
        flush()
        return out
    }

    /// One block's text with its bold, italic and code marks applied; the text as it is when it does not parse.
    public static func attributed(_ text: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        return (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
    }

    /// `text` as plain lines, for a place that cannot draw Markdown (a list row, a notification): the marks are gone, a
    /// heading is its own line and a bullet starts with a bullet sign. Text with no Markdown in it is returned as it is.
    public static func plainText(_ text: String) -> String {
        guard looksLikeMarkdown(text) else { return text }
        var lines: [String] = []
        for block in blocks(text) {
            switch block {
            case .heading(_, let t):
                if !lines.isEmpty { lines.append("") }
                lines.append(stripMarks(t))
            case .paragraph(let t): lines.append(stripMarks(t))
            case .bullet(let t, let depth): lines.append(String(repeating: "  ", count: depth) + "\u{2022} " + stripMarks(t))
            case .numbered(let n, let t): lines.append("\(n). " + stripMarks(t))
            }
        }
        return lines.joined(separator: "\u{0A}")
    }

    /// The first line of `text` with its marks gone: what a list row shows as the gist of a summary.
    public static func firstLine(_ text: String) -> String {
        // One plain paragraph (every summary written before headings and bullets) is cut at its first line break.
        guard looksLikeMarkdown(text) else {
            return text.split(whereSeparator: \.isNewline).first.map { String($0).trimmingCharacters(in: .whitespaces) } ?? ""
        }
        for block in blocks(text) {
            switch block {
            case .heading(_, let t), .paragraph(let t), .bullet(let t, _), .numbered(_, let t): return stripMarks(t)
            }
        }
        return ""
    }

    private static func stripMarks(_ text: String) -> String {
        String(attributed(text).characters)
    }
}
