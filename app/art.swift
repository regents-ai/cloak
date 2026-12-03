// Draws the app's icon and the picture behind the install window, for
// app/art.sh, which packs them as app/AppIcon.icns and
// app/install-window.tiff. Both files are committed; run app/art.sh again
// only when the drawing changes.
//
// The icon is the Regents crown, block for block as the design system's
// logos/regents-crown-flat-dark.svg draws it, on that file's near-black, in
// macOS proportions: an 824-pixel tile on a 1024 canvas with the system's
// continuous corners and a soft shadow (Sean's "11. a", 20 November 2026).
//
//     swift app/art.swift <folder for the pictures>
import AppKit
import SwiftUI

// The master's blocks: 34 units square on a 36-unit pitch, from the corner
// of its first block.
let blocks: [(CGFloat, CGFloat)] = [
    (0, 0), (72, 0), (144, 0),
    (0, 36), (36, 36), (72, 36), (108, 36), (144, 36),
    (0, 72), (36, 72), (72, 72), (108, 72), (144, 72),
]

func grey(_ hex: Int, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(
        srgbRed: CGFloat((hex >> 16) & 255) / 255, green: CGFloat((hex >> 8) & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: alpha)
}

/// A canvas with its origin at the top left.
func canvas(_ width: Int, _ height: Int) -> CGContext {
    let context = CGContext(
        data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.translateBy(x: 0, y: CGFloat(height))
    context.scaleBy(x: 1, y: -1)
    return context
}

func write(_ context: CGContext, _ path: String) {
    let png = NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
    try! png.write(to: URL(fileURLWithPath: path))
}

/// The crown at 3 pixels a unit (blocks 102 on a pitch of 108), centred on
/// the tile.
func icon() -> CGContext {
    let context = canvas(1024, 1024)
    let tile = Path(roundedRect: CGRect(x: 100, y: 100, width: 824, height: 824), cornerRadius: 185.4, style: .continuous).cgPath
    context.saveGState()
    context.setShadow(offset: CGSize(width: 0, height: -10), blur: 20, color: grey(0x000000, 0.30))
    context.addPath(tile)
    context.setFillColor(grey(0x0A0A0A))
    context.fillPath()
    context.restoreGState()
    // A faint edge, so the tile keeps its shape on a dark background. Half
    // of the line falls outside the clip.
    context.saveGState()
    context.addPath(tile)
    context.clip()
    context.addPath(tile)
    context.setStrokeColor(grey(0xFFFFFF, 0.12))
    context.setLineWidth(6)
    context.strokePath()
    context.restoreGState()
    let unit: CGFloat = 3
    let x = 100 + (824 - 178 * unit) / 2, y = 100 + (824 - 106 * unit) / 2
    context.setFillColor(grey(0xF5F5F2))
    for block in blocks {
        context.fill(CGRect(x: x + block.0 * unit, y: y + block.1 * unit, width: 34 * unit, height: 34 * unit))
    }
    return context
}

/// The 640 × 400 Finder background. Finder supplies the names and icons.
/// Keep the arrow centered on the icon row in app/install-window.py.
func installWindow(scale: CGFloat) -> CGContext {
    let context = canvas(Int(640 * scale), Int(400 * scale))
    context.scaleBy(x: scale, y: scale)
    let colorSpace = context.colorSpace!

    func gradient(_ colors: [CGColor], locations: [CGFloat]? = nil) -> CGGradient {
        CGGradient(colorsSpace: colorSpace, colors: colors as CFArray, locations: locations)!
    }

    func glow(_ color: Int, at center: CGPoint, radius: CGFloat, opacity: CGFloat) {
        context.drawRadialGradient(
            gradient([grey(color, opacity), grey(color, 0)]),
            startCenter: center, startRadius: 0, endCenter: center, endRadius: radius, options: [])
    }

    // One diagonal wash rises behind both black Finder labels.
    context.drawLinearGradient(
        gradient([grey(0x10192F), grey(0x30345B), grey(0x8584B0), grey(0xA197CE)],
                 locations: [0, 0.30, 0.60, 1]),
        start: CGPoint(x: 360, y: 0), end: CGPoint(x: 250, y: 350),
        options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    glow(0x496BB2, at: CGPoint(x: -54, y: 164), radius: 466, opacity: 0.52)
    glow(0x6B3E99, at: CGPoint(x: 669, y: 64), radius: 480, opacity: 0.53)
    glow(0xC4A1EB, at: CGPoint(x: 404, y: 483), radius: 412, opacity: 0.40)

    // Only the inner edges of the glass are visible. The color wash runs underneath.
    context.saveGState()
    context.clip(to: CGRect(x: 315, y: 0, width: 10, height: 400))
    context.drawLinearGradient(
        gradient([grey(0x0D1028, 0), grey(0x0D1028, 0.18), grey(0x0D1028, 0.06),
                  grey(0x0D1028, 0.06), grey(0xEEE8FF, 0.12), grey(0xEEE8FF, 0)],
                 locations: [0, 0.14, 0.28, 0.72, 0.88, 1]),
        start: CGPoint(x: 315, y: 0), end: CGPoint(x: 325, y: 0), options: [])
    context.restoreGState()

    let arrow = CGMutablePath()
    arrow.move(to: CGPoint(x: 296, y: 180))
    arrow.addLine(to: CGPoint(x: 342, y: 180))
    arrow.move(to: CGPoint(x: 327, y: 165))
    arrow.addLine(to: CGPoint(x: 342, y: 180))
    arrow.addLine(to: CGPoint(x: 327, y: 195))
    context.setLineCap(.round)
    context.setLineJoin(.round)
    context.addPath(arrow)
    context.setLineWidth(8)
    context.replacePathWithStrokedPath()
    context.clip()
    context.drawLinearGradient(
        gradient([grey(0xF1F5FF), grey(0xC0CBFF), grey(0xB891EC)]),
        start: CGPoint(x: 320, y: 161), end: CGPoint(x: 320, y: 199),
        options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    return context
}

let out = CommandLine.arguments[1]
write(icon(), out + "/icon.png")
write(installWindow(scale: 1), out + "/install-window.png")
write(installWindow(scale: 2), out + "/install-window@2x.png")
