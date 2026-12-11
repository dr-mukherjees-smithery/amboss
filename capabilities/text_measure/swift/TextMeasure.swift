import Foundation

#if canImport(UIKit)
    import UIKit
    private typealias PlatformFont = UIFont
#else
    import AppKit
    private typealias PlatformFont = NSFont
#endif

// Where a styled text's lines break, behind `amboss_text_measure_line_ends`
// (`src/apple.rs`): TextKit 1 – an `NSLayoutManager` on a container of the
// request's width, no line fragment padding, as a `UITextView` lays out its
// text. Synchronous, on the caller's thread; no view.

/// The typed failure `src/apple.rs` reads: the font's name as its message.
private let unknownFontCode: Int32 = 0

/// What a hidden mark is set in: a font at no size worth drawing, so it
/// takes (almost) no room – the size an app draws hidden marks with too.
private let hiddenSize: CGFloat = 0.01

private struct WireFont: Decodable {
    let kind: String
    let name: String?
    let size: CGFloat
}

private struct WireRun: Decodable {
    let start: Int
    let length: Int
    let font: WireFont
}

private struct WireIndent: Decodable {
    let start: Int
    let length: Int
    let firstLine: CGFloat
    let head: CGFloat
}

private struct WireRequest: Decodable {
    let text: String
    let width: CGFloat
    let base: WireFont
    let runs: [WireRun]
    let indents: [WireIndent]
}

private struct UnknownFont: Error {
    let name: String
}

private func font(_ wire: WireFont) throws -> PlatformFont {
    switch wire.kind {
    case "named":
        let name = wire.name ?? ""
        guard let font = PlatformFont(name: name, size: wire.size) else { throw UnknownFont(name: name) }
        return font
    case "monospace":
        return PlatformFont.monospacedSystemFont(ofSize: wire.size, weight: .regular)
    default:
        return PlatformFont.systemFont(ofSize: hiddenSize)
    }
}

/// The request's text in its fonts and indents.
private func styled(_ request: WireRequest) throws -> NSAttributedString {
    let result = NSMutableAttributedString(string: request.text, attributes: [.font: try font(request.base)])
    for run in request.runs {
        result.addAttribute(.font, value: try font(run.font), range: NSRange(location: run.start, length: run.length))
    }
    for indent in request.indents {
        let style = NSMutableParagraphStyle()
        style.firstLineHeadIndent = indent.firstLine
        style.headIndent = indent.head
        result.addAttribute(.paragraphStyle, value: style, range: NSRange(location: indent.start, length: indent.length))
    }
    return result
}

/// The UTF-16 end of every laid-out line.
private func lineEnds(_ request: WireRequest) throws -> [Int] {
    let storage = NSTextStorage(attributedString: try styled(request))
    let layout = NSLayoutManager()
    storage.addLayoutManager(layout)
    let container = NSTextContainer(size: CGSize(width: request.width, height: .greatestFiniteMagnitude))
    container.lineFragmentPadding = 0
    layout.addTextContainer(container)
    var ends: [Int] = []
    layout.enumerateLineFragments(forGlyphRange: layout.glyphRange(for: container)) { _, _, _, glyphs, _ in
        ends.append(NSMaxRange(layout.characterRange(forGlyphRange: glyphs, actualGlyphRange: nil)))
    }
    return ends
}

@_cdecl("amboss_text_measure_line_ends")
public func ambossTextMeasureLineEnds(
    requestJson: UnsafePointer<CChar>, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    do {
        let request = try JSONDecoder().decode(WireRequest.self, from: Data(String(cString: requestJson).utf8))
        return ambossAnswer(try JSONEncoder().encode(try lineEnds(request)), out, outLength, err)
    } catch let unknown as UnknownFont {
        return ambossFailWith(unknownFontCode, unknown.name, err)
    } catch {
        return ambossFail("text measure: \(error)", err)
    }
}
