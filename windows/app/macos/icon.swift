// Draws the eufyX mark as a macOS app icon set (assets/eufyx.icns is made from it by bundle.sh --icon):
// swift icon.swift <out.iconset>
//
// The mark (see CLAUDE.md): two crossed round-capped strokes, the front one white and the back one #c7dbff, on a
// rounded square in #4f8cff; strokes from 34% to 66% of the tile, 9.4% thick, corner radius 23%. On macOS's icon
// grid the tile is 824 of 1024 points, centred, with a soft shadow below it.
import AppKit

let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "eufyx.iconset"
try? FileManager.default.createDirectory(atPath: out, withIntermediateDirectories: true)

func rgb(_ hex: UInt32) -> CGColor {
    CGColor(srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255, blue: CGFloat(hex & 0xff) / 255, alpha: 1)
}

func draw(px: Int) -> Data {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let ctx = CGContext(data: nil, width: px, height: px, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    let s = CGFloat(px) / 1024
    ctx.scaleBy(x: s, y: s)
    // (Core Graphics' y axis points up: the mark is symmetric, so only the strokes' order matters.)
    let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
    let radius = tile.width * 0.23
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -10), blur: 24, color: CGColor(gray: 0, alpha: 0.3))
    ctx.addPath(CGPath(roundedRect: tile, cornerWidth: radius, cornerHeight: radius, transform: nil))
    ctx.setFillColor(rgb(0x4f8cff))
    ctx.fillPath()
    ctx.restoreGState()
    let a = tile.minX + tile.width * 0.34, b = tile.minX + tile.width * 0.66
    ctx.setLineWidth(tile.width * 0.094)
    ctx.setLineCap(.round)
    // The back stroke (top right to bottom left), then the front one over it (top left to bottom right).
    ctx.setStrokeColor(rgb(0xc7dbff))
    ctx.move(to: CGPoint(x: b, y: b)); ctx.addLine(to: CGPoint(x: a, y: a)); ctx.strokePath()
    ctx.setStrokeColor(rgb(0xffffff))
    ctx.move(to: CGPoint(x: a, y: b)); ctx.addLine(to: CGPoint(x: b, y: a)); ctx.strokePath()
    let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
    return rep.representation(using: .png, properties: [:])!
}

for (name, px) in [("16x16", 16), ("16x16@2x", 32), ("32x32", 32), ("32x32@2x", 64), ("128x128", 128), ("128x128@2x", 256),
                   ("256x256", 256), ("256x256@2x", 512), ("512x512", 512), ("512x512@2x", 1024)] {
    try! draw(px: px).write(to: URL(fileURLWithPath: "\(out)/icon_\(name).png"))
}
