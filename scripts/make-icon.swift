// Renders the Glance app icon as a 1024×1024 PNG.
// Usage: swift scripts/make-icon.swift <output.png>
import CoreGraphics
import Foundation
import ImageIO

let size = 1024
let space = CGColorSpace(name: CGColorSpace.sRGB)!
let ctx = CGContext(
    data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
    space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!

func gray(_ white: CGFloat, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(colorSpace: space, components: [white, white, white, alpha])!
}

// macOS icon grid: an 824pt rounded square centred on the 1024pt canvas.
let plate = CGRect(x: 100, y: 100, width: 824, height: 824)
let shape = CGPath(roundedRect: plate, cornerWidth: 185, cornerHeight: 185, transform: nil)

ctx.addPath(shape)
ctx.clip()
let gradient = CGGradient(
    colorsSpace: space, colors: [gray(0.19), gray(0.06)] as CFArray, locations: [0, 1])!
ctx.drawLinearGradient(
    gradient, start: CGPoint(x: 0, y: plate.maxY), end: CGPoint(x: 0, y: plate.minY), options: [])

// Two peaks and a sun.
func triangle(_ a: (CGFloat, CGFloat), _ b: (CGFloat, CGFloat), _ c: (CGFloat, CGFloat), _ color: CGColor) {
    ctx.move(to: CGPoint(x: a.0, y: a.1))
    ctx.addLine(to: CGPoint(x: b.0, y: b.1))
    ctx.addLine(to: CGPoint(x: c.0, y: c.1))
    ctx.closePath()
    ctx.setFillColor(color)
    ctx.fillPath()
}
triangle((500, 350), (655, 545), (810, 350), gray(0.93, 0.45))
triangle((214, 350), (424, 630), (634, 350), gray(0.93))
ctx.setFillColor(gray(0.93))
ctx.fillEllipse(in: CGRect(x: 640, y: 640, width: 96, height: 96))

let url = URL(fileURLWithPath: CommandLine.arguments[1]) as CFURL
let out = CGImageDestinationCreateWithURL(url, "public.png" as CFString, 1, nil)!
CGImageDestinationAddImage(out, ctx.makeImage()!, nil)
precondition(CGImageDestinationFinalize(out), "could not write icon")
