// Generate the macOS icon set from the same artwork used by the README.
// assets/link.png is the 1024 px render of assets/link.svg.
import AppKit

let root = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let source = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent().deletingLastPathComponent()
    .appendingPathComponent("assets/link.png")
guard let image = NSImage(contentsOf: source) else {
    fatalError("Cannot read \(source.path)")
}
for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let pixels = points * scale
        let canvas = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let context = NSGraphicsContext(bitmapImageRep: canvas)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        context.imageInterpolation = .high
        // Preserve the desktop bundle's original inset on the macOS icon grid.
        let inset = (CGFloat(pixels) * 92 / 1024).rounded()
        let size = CGFloat(pixels) - 2 * inset
        image.draw(in: NSRect(x: inset, y: inset, width: size, height: size),
                   from: .zero, operation: .copy, fraction: 1)
        context.flushGraphics()
        NSGraphicsContext.restoreGraphicsState()
        let suffix = scale == 1 ? "" : "@2x"
        let file = root.appendingPathComponent("icon_\(points)x\(points)\(suffix).png")
        try canvas.representation(using: .png, properties: [:])!.write(to: file)
    }
}
