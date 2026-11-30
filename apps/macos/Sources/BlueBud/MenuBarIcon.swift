import AppKit

/// The menu-bar icon: the app icon's earbud as a solid silhouette (head and vertical stem,
/// the ear tip set off by a thin gap and showing its opening) with the sprout on top, drawn
/// from vector paths on a 20 × 20 grid. A template image, so macOS colours it for light and
/// dark menu bars and when highlighted. Solid shapes, because outlines run together at
/// 18 pt; a vertical stem, because a diagonal one read as a magnifying glass.
enum MenuBarIcon {
    static let image: NSImage = {
        let image = NSImage(size: NSSize(width: 18, height: 18), flipped: true) { rect in
            let scale = rect.width / 20
            let transform = NSAffineTransform()
            transform.scale(by: scale)
            transform.concat()
            NSColor.black.set()

            // Stem and head.
            NSBezierPath(
                roundedRect: NSRect(x: 11, y: 12, width: 2.8, height: 7), xRadius: 1.4, yRadius: 1.4
            ).fill()
            let head = NSBezierPath(ovalIn: NSRect(x: 12.2 - 5.2, y: 9.8 - 4.2, width: 10.4, height: 8.4))
            var tilt = AffineTransform(translationByX: 12.2, byY: 9.8)
            tilt.rotate(byDegrees: -14)
            tilt.translate(x: -12.2, y: -9.8)
            head.transform(using: tilt)
            head.fill()

            // The gap that sets the ear tip off the head.
            NSGraphicsContext.current?.compositingOperation = .clear
            NSBezierPath(ovalIn: NSRect(x: 7.4 - 3.9, y: 11.4 - 4.1, width: 7.8, height: 8.2)).fill()
            NSGraphicsContext.current?.compositingOperation = .sourceOver

            // The ear tip with its opening.
            let tip = NSBezierPath(ovalIn: NSRect(x: 7.4 - 3, y: 11.4 - 3.1, width: 6, height: 6.2))
            tip.append(NSBezierPath(ovalIn: NSRect(x: 6.9 - 1.05, y: 11.6 - 1.2, width: 2.1, height: 2.4)))
            tip.windingRule = .evenOdd
            tip.fill()

            // The sprout.
            let sprout = NSBezierPath()
            sprout.move(to: NSPoint(x: 12.8, y: 5.8))
            sprout.quad(to: NSPoint(x: 14.2, y: 3.2), control: NSPoint(x: 13.1, y: 4.2))
            sprout.lineWidth = 1.5
            sprout.lineCapStyle = .round
            sprout.stroke()
            for (control1, tip, control2) in [
                (NSPoint(x: 16.6, y: 1.3), NSPoint(x: 19.2, y: 2.5), NSPoint(x: 17.2, y: 4.9)),
                (NSPoint(x: 12.8, y: 1.0), NSPoint(x: 10.2, y: 1.5), NSPoint(x: 11.6, y: 3.8)),
            ] {
                let leaf = NSBezierPath()
                leaf.move(to: NSPoint(x: 14.2, y: 3.2))
                leaf.quad(to: tip, control: control1)
                leaf.quad(to: NSPoint(x: 14.2, y: 3.2), control: control2)
                leaf.close()
                leaf.fill()
            }
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = "BlueBud"
        return image
    }()
}

private extension NSBezierPath {
    /// A quadratic Bézier segment, as SVG's `Q`, expressed as the equivalent cubic.
    func quad(to end: NSPoint, control: NSPoint) {
        let start = currentPoint
        let control1 = NSPoint(x: start.x + 2 / 3 * (control.x - start.x), y: start.y + 2 / 3 * (control.y - start.y))
        let control2 = NSPoint(x: end.x + 2 / 3 * (control.x - end.x), y: end.y + 2 / 3 * (control.y - end.y))
        curve(to: end, controlPoint1: control1, controlPoint2: control2)
    }
}
