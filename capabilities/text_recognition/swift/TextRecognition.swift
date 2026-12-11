import CoreGraphics
import Foundation
import Vision

// Handwriting read as text with Vision: the strokes drawn dark on white,
// enlarged (what text recognition reads best), read at the accurate level
// with language correction, in the languages asked for where Vision knows
// them. The lines come back top to bottom, their boxes in the strokes'
// coordinates (origin upper left, y growing downwards).

private struct Point: Decodable {
    let x: Double
    let y: Double
    let width: Double
}

private struct Stroke: Decodable {
    let points: [Point]
}

private struct Box: Encodable {
    let x: Double
    let y: Double
    let width: Double
    let height: Double
}

private struct Line: Encodable {
    let text: String
    let confidence: Float
    let box: Box
}

/// Room around the strokes, in the strokes' units.
private let margin = 16.0
/// Pixels per unit of the strokes.
private let pixelsPerUnit = 3.0
/// The largest picture drawn, either side, in pixels.
private let largestSide = 8192.0

/// The typed failure the contract calls unavailable.
private let unavailable: Int32 = 0

/// Where the strokes lie, their widths and the margin included.
private struct Area {
    let minX: Double
    let minY: Double
    let width: Double
    let height: Double

    init?(_ points: [Point]) {
        guard let first = points.first else { return nil }
        var minX = first.x
        var minY = first.y
        var maxX = first.x
        var maxY = first.y
        for point in points {
            let half = point.width / 2
            minX = min(minX, point.x - half)
            minY = min(minY, point.y - half)
            maxX = max(maxX, point.x + half)
            maxY = max(maxY, point.y + half)
        }
        self.minX = minX - margin
        self.minY = minY - margin
        width = maxX - minX + 2 * margin
        height = maxY - minY + 2 * margin
    }
}

/// The strokes, black on white, `pixelsPerUnit` pixels a unit; the image's
/// top left is the area's.
private func picture(of strokes: [Stroke], in area: Area) -> CGImage? {
    let pixelWidth = Int((area.width * pixelsPerUnit).rounded(.up))
    let pixelHeight = Int((area.height * pixelsPerUnit).rounded(.up))
    guard pixelWidth > 0, pixelHeight > 0, Double(pixelWidth) <= largestSide, Double(pixelHeight) <= largestSide,
        let context = CGContext(
            data: nil, width: pixelWidth, height: pixelHeight, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
    else { return nil }
    context.setFillColor(gray: 1, alpha: 1)
    context.fill(CGRect(x: 0, y: 0, width: pixelWidth, height: pixelHeight))
    // Core Graphics' origin is the lower left: flip, enlarge, move the area
    // to the origin.
    context.translateBy(x: 0, y: CGFloat(pixelHeight))
    context.scaleBy(x: CGFloat(pixelsPerUnit), y: -CGFloat(pixelsPerUnit))
    context.translateBy(x: -CGFloat(area.minX), y: -CGFloat(area.minY))
    context.setStrokeColor(gray: 0, alpha: 1)
    context.setFillColor(gray: 0, alpha: 1)
    context.setLineCap(.round)
    context.setLineJoin(.round)
    for stroke in strokes {
        guard let first = stroke.points.first else { continue }
        if stroke.points.count == 1 {
            let radius = max(first.width / 2, 0.5)
            context.fillEllipse(
                in: CGRect(x: first.x - radius, y: first.y - radius, width: 2 * radius, height: 2 * radius))
            continue
        }
        for (from, to) in zip(stroke.points, stroke.points.dropFirst()) {
            context.setLineWidth(CGFloat(max((from.width + to.width) / 2, 1)))
            context.move(to: CGPoint(x: from.x, y: from.y))
            context.addLine(to: CGPoint(x: to.x, y: to.y))
            context.strokePath()
        }
    }
    return context.makeImage()
}

private func decoded<T: Decodable>(_ type: T.Type, _ json: UnsafePointer<CChar>?) -> T? {
    guard let json else { return nil }
    return try? JSONDecoder().decode(type, from: Data(String(cString: json).utf8))
}

@_cdecl("amboss_text_recognition_recognize")
public func ambossTextRecognitionRecognize(
    strokesJson: UnsafePointer<CChar>?, languagesJson: UnsafePointer<CChar>?, out: AmbossOut,
    outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    guard let strokes = decoded([Stroke].self, strokesJson) else {
        return ambossFail("the strokes could not be decoded", err)
    }
    let wanted = decoded([String].self, languagesJson) ?? []
    guard let area = Area(strokes.flatMap(\.points)) else { return ambossAnswer(Data("[]".utf8), out, outLength, err) }
    guard let image = picture(of: strokes, in: area) else {
        return ambossFail("the strokes could not be drawn (\(area.width) × \(area.height))", err)
    }

    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = true
    // The build's minimum OS may be older than the recognizer: ask for the
    // newest it has, as an app built for a recent OS gets by default.
    if #available(iOS 16, macOS 13, macCatalyst 16, *) {
        request.revision = VNRecognizeTextRequestRevision3
    }
    if !wanted.isEmpty {
        let supported = (try? request.supportedRecognitionLanguages()) ?? []
        let known = wanted.filter { language in
            supported.contains { $0 == language || $0.hasPrefix(language + "-") || language.hasPrefix($0 + "-") }
        }
        if !known.isEmpty { request.recognitionLanguages = known }
    }
    do {
        try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
    } catch let error as NSError
        where error.domain == VNErrorDomain && error.code == VNErrorCode.unsupportedRequest.rawValue
    {
        return ambossFailWith(unavailable, "Vision cannot read text here: \(error.localizedDescription)", err)
    } catch {
        return ambossFail("Vision failed: \(error.localizedDescription)", err)
    }
    // Top to bottom, as written (Vision's origin is the lower left).
    let observations = (request.results ?? []).sorted { $0.boundingBox.origin.y > $1.boundingBox.origin.y }
    let lines = observations.compactMap { observation -> Line? in
        guard let candidate = observation.topCandidates(1).first else { return nil }
        let pixels = VNImageRectForNormalizedRect(observation.boundingBox, image.width, image.height)
        return Line(
            text: candidate.string, confidence: candidate.confidence,
            box: Box(
                x: area.minX + Double(pixels.minX) / pixelsPerUnit,
                y: area.minY + (Double(image.height) - Double(pixels.maxY)) / pixelsPerUnit,
                width: Double(pixels.width) / pixelsPerUnit,
                height: Double(pixels.height) / pixelsPerUnit))
    }
    guard let json = try? JSONEncoder().encode(lines) else {
        return ambossFail("the lines read could not be encoded", err)
    }
    return ambossAnswer(json, out, outLength, err)
}
