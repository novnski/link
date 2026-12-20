// AppKit is used at packaging time only. Keep the app icon reproducible
// without an image download, fonts or runtime raster dependencies.
import AppKit

let root = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let pixels = points * scale
        let dimension = CGFloat(pixels)
        let canvas = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let context = NSGraphicsContext(bitmapImageRep: canvas)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        let cg = context.cgContext
        cg.scaleBy(x: dimension / 1024, y: dimension / 1024)
        let shape = NSBezierPath(roundedRect: NSRect(x: 92, y: 92, width: 840, height: 840),
                                 xRadius: 194, yRadius: 194)
        let top = NSColor(srgbRed: 0.18, green: 0.24, blue: 0.38, alpha: 1)
        let bottom = NSColor(srgbRed: 0.045, green: 0.07, blue: 0.14, alpha: 1)
        NSGradient(starting: top, ending: bottom)!.draw(in: shape, angle: -90)
        NSColor.white.withAlphaComponent(0.16).setStroke()
        shape.lineWidth = 4
        shape.stroke()
        cg.translateBy(x: 512, y: 512)
        cg.rotate(by: .pi / 4)
        for color in [NSColor(srgbRed: 0.42, green: 0.94, blue: 0.83, alpha: 1),
                      NSColor(srgbRed: 0.60, green: 0.74, blue: 1.0, alpha: 1)] {
            color.setStroke()
            let link = NSBezierPath()
            link.move(to: CGPoint(x: 55, y: 144))
            link.line(to: CGPoint(x: -171, y: 144))
            link.appendArc(withCenter: CGPoint(x: -171, y: 0), radius: 144,
                           startAngle: 90, endAngle: 270, clockwise: false)
            link.line(to: CGPoint(x: -140, y: -144))
            link.lineWidth = 88
            link.lineCapStyle = .round
            link.stroke()
            cg.rotate(by: .pi)
        }
        let bar = NSBezierPath()
        bar.move(to: CGPoint(x: -141, y: 0))
        bar.line(to: CGPoint(x: 141, y: 0))
        NSColor.white.setStroke()
        bar.lineWidth = 80
        bar.lineCapStyle = .round
        bar.stroke()
        context.flushGraphics()
        NSGraphicsContext.restoreGraphicsState()
        let suffix = scale == 1 ? "" : "@2x"
        let file = root.appendingPathComponent("icon_\(points)x\(points)\(suffix).png")
        try canvas.representation(using: .png, properties: [:])!.write(to: file)
    }
}
