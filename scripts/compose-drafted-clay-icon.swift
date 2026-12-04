// Build the macOS tile around a transparent P rendered by Plonk.
// Usage: swift scripts/compose-drafted-clay-icon.swift native-p.png icon.png
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

guard CommandLine.arguments.count == 3 else {
    fatalError("Pass the native P PNG and the output icon PNG.")
}
let input = URL(fileURLWithPath: CommandLine.arguments[1])
let output = URL(fileURLWithPath: CommandLine.arguments[2])
guard let source = CGImageSourceCreateWithURL(input as CFURL, nil),
      let nativeP = CGImageSourceCreateImageAtIndex(source, 0, nil),
      [CGImageAlphaInfo.first, .last, .premultipliedFirst, .premultipliedLast]
        .contains(nativeP.alphaInfo) else {
    fatalError("The native part layer must be a PNG with transparency.")
}
let space = CGColorSpace(name: CGColorSpace.sRGB)!
let ctx = CGContext(data: nil, width: 1024, height: 1024, bitsPerComponent: 8,
                    bytesPerRow: 0, space: space,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
func rgb(_ h: UInt32, _ a: CGFloat = 1) -> CGColor {
    let c = [CGFloat(h >> 16) / 255, CGFloat((h >> 8) & 255) / 255,
             CGFloat(h & 255) / 255, a]
    return CGColor(colorSpace: space, components: c)!
}
func round(_ rect: CGRect, _ radius: CGFloat) -> CGPath {
    CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)
}
func stroke(_ path: CGPath, _ color: CGColor, _ width: CGFloat) {
    ctx.addPath(path)
    ctx.setStrokeColor(color)
    ctx.setLineWidth(width)
    ctx.strokePath()
}
func line(_ points: [CGPoint], _ color: CGColor, _ width: CGFloat) {
    let p = CGMutablePath()
    p.addLines(between: points)
    stroke(p, color, width)
}
let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
let outline = round(tile, 196)
ctx.setAllowsAntialiasing(true)
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -7), blur: 17, color: rgb(0x1C100D, 0.42))
ctx.addPath(outline)
ctx.setFillColor(rgb(0xE58162))
ctx.fillPath()
ctx.restoreGState()

ctx.saveGState()
ctx.addPath(outline)
ctx.clip()
let gradient = CGGradient(colorsSpace: space,
    colors: [rgb(0xFFAD91), rgb(0xF69575), rgb(0xE47C60), rgb(0xD87056)] as CFArray,
    locations: [0, 0.37, 0.75, 1])!
ctx.drawLinearGradient(gradient, start: CGPoint(x: 240, y: 969),
    end: CGPoint(x: 785, y: 102), options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
stroke(round(tile.insetBy(dx: 5, dy: 5), 191), rgb(0xFFD2BE, 0.91), 10)
stroke(round(tile.insetBy(dx: 15, dy: 15), 181), rgb(0xB75943, 0.58), 5)
stroke(round(tile.insetBy(dx: 21, dy: 21), 175), rgb(0xFFBEA4, 0.60), 3)

let darkInk = rgb(0x272023, 0.74)
let fineInk = rgb(0x332327, 0.54)
let left: CGFloat = 204, right: CGFloat = 820, bottom: CGFloat = 222, top: CGFloat = 812
for (x, dx) in [(left, 1.0), (right, -1.0)] {
    for (y, dy) in [(bottom, 1.0), (top, -1.0)] {
        line([CGPoint(x: x + dx * 145, y: y), CGPoint(x: x, y: y),
              CGPoint(x: x, y: y + dy * 145)], darkInk, 7)
    }
}
let grid = CGRect(x: 300, y: 281, width: 424, height: 472)
ctx.setLineDash(phase: 0, lengths: [17, 16])
stroke(CGPath(rect: grid, transform: nil), fineInk, 5)
ctx.setLineDash(phase: 0, lengths: [])
for x in [366.0, 438, 512, 586, 658] {
    let d: CGFloat = x == 512 ? 35 : 22
    line([CGPoint(x: x, y: bottom), CGPoint(x: x, y: bottom + d)], fineInk, 5)
    line([CGPoint(x: x, y: top), CGPoint(x: x, y: top - d)], fineInk, 5)
}
for y in [368.0, 445, 520, 596, 672] {
    let d: CGFloat = y == 520 ? 36 : 24
    line([CGPoint(x: left + 4, y: y), CGPoint(x: left + 4 + d, y: y)], fineInk, 5)
    line([CGPoint(x: right - 4, y: y), CGPoint(x: right - 4 - d, y: y)], fineInk, 5)
}
for (x, y) in [(grid.minX, grid.minY), (grid.maxX, grid.maxY)] {
    line([CGPoint(x: x - 29, y: y), CGPoint(x: x + 29, y: y)], darkInk, 5)
    line([CGPoint(x: x, y: y - 29), CGPoint(x: x, y: y + 29)], darkInk, 5)
}

// Draw the supplied render, not an illustrated or traced P.
ctx.saveGState()
ctx.interpolationQuality = .high
ctx.setShadow(offset: CGSize(width: 22, height: -23), blur: 7, color: rgb(0x652E26, 0.61))
ctx.draw(nativeP, in: CGRect(x: 176, y: 183, width: 672, height: 672))
ctx.restoreGState()
ctx.restoreGState()

let encoded = CGImageDestinationCreateWithURL(output as CFURL,
    UTType.png.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(encoded, ctx.makeImage()!, nil)
precondition(CGImageDestinationFinalize(encoded))
