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

    context.drawLinearGradient(
        gradient([grey(0x0B1429), grey(0x171832), grey(0x1F102E)]),
        start: CGPoint(x: 0, y: 0), end: CGPoint(x: 640, y: 400), options: [])
    glow(0x426AC5, at: CGPoint(x: 92, y: 122), radius: 278, opacity: 0.64)
    glow(0x9765DE, at: CGPoint(x: 610, y: 60), radius: 330, opacity: 0.53)
    glow(0x7649C3, at: CGPoint(x: 394, y: 400), radius: 310, opacity: 0.34)

    // Finder's tab bar can reduce the visible image height to 360 points.
    for (rect, tint, labelX) in [
        (CGRect(x: 12, y: 12, width: 301, height: 336), 0xB6D6FF, CGFloat(170)),
        (CGRect(x: 327, y: 12, width: 301, height: 336), 0xDFBDFF, CGFloat(470)),
    ] {
        let panel = CGPath(roundedRect: rect, cornerWidth: 23, cornerHeight: 23, transform: nil)
        context.saveGState()
        context.addPath(panel)
        context.clip()
        context.drawLinearGradient(
            gradient([grey(tint, 0.18), grey(tint, 0.07), grey(tint, 0.025)]),
            start: CGPoint(x: rect.minX, y: rect.minY),
            end: CGPoint(x: rect.maxX, y: rect.maxY), options: [])
        glow(tint, at: CGPoint(x: rect.midX, y: 157), radius: 142, opacity: 0.17)
        // Finder draws its labels in black over a custom picture, even in Dark Mode.
        let labelLight = CGPoint(x: labelX, y: 250)
        context.drawRadialGradient(
            gradient([grey(tint, 0.58), grey(tint, 0.49), grey(tint, 0)], locations: [0, 0.35, 1]),
            startCenter: labelLight, startRadius: 0, endCenter: labelLight, endRadius: 128, options: [])
        context.restoreGState()
        context.addPath(panel)
        context.setStrokeColor(grey(tint, 0.28))
        context.setLineWidth(1)
        context.strokePath()
    }

    context.saveGState()
    context.clip(to: CGRect(x: 319.5, y: 18, width: 1, height: 324))
    context.drawLinearGradient(
        gradient([grey(0xD4CEFF, 0.04), grey(0xD4CEFF, 0.38), grey(0xD4CEFF, 0.07)]),
        start: CGPoint(x: 320, y: 18), end: CGPoint(x: 320, y: 342), options: [])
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
