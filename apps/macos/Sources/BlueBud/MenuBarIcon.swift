import AppKit

/// The menu-bar icon: the app icon's earbud as a solid silhouette (head and vertical stem,
/// the ear tip set off by a thin gap and showing its opening) with two broad leaves, drawn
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

            // Center a smaller earbud below the leaves.
            NSGraphicsContext.saveGraphicsState()
            let bodyTransform = NSAffineTransform()
            bodyTransform.translateX(by: 10, yBy: 13)
            bodyTransform.scale(by: 0.84)
            bodyTransform.translateX(by: -10.675, yBy: -13.125)
            bodyTransform.concat()

            // Stem and head.
            NSBezierPath(
                roundedRect: NSRect(x: 10.9, y: 13, width: 2.5, height: 6), xRadius: 1.25, yRadius: 1.25
            ).fill()
            let head = NSBezierPath(ovalIn: NSRect(x: 12 - 4.6, y: 11 - 3.7, width: 9.2, height: 7.4))
            var tilt = AffineTransform(translationByX: 12, byY: 11)
            tilt.rotate(byDegrees: -14)
            tilt.translate(x: -12, y: -11)
            head.transform(using: tilt)
            head.fill()

            // The gap that sets the ear tip off the head.
            NSGraphicsContext.current?.compositingOperation = .clear
            NSBezierPath(ovalIn: NSRect(x: 7.4 - 3.5, y: 12.4 - 3.6, width: 7, height: 7.2)).fill()
            NSGraphicsContext.current?.compositingOperation = .sourceOver

            // The ear tip with its opening.
            let tip = NSBezierPath(ovalIn: NSRect(x: 7.4 - 2.65, y: 12.4 - 2.75, width: 5.3, height: 5.5))
            tip.append(NSBezierPath(ovalIn: NSRect(x: 6.9 - 0.95, y: 12.6 - 1.05, width: 1.9, height: 2.1)))
            tip.windingRule = .evenOdd
            tip.fill()
            NSGraphicsContext.restoreGraphicsState()

            // Broad leaves remain separate silhouettes at 18 pt.
            let sprout = NSBezierPath()
            sprout.move(to: NSPoint(x: 11.2, y: 10.2))
            sprout.quad(to: NSPoint(x: 10.8, y: 7.5), control: NSPoint(x: 11.2, y: 8.7))
            sprout.lineWidth = 1.5
            sprout.lineCapStyle = .round
            sprout.stroke()
            let leaf = NSBezierPath()
            leaf.move(to: NSPoint(x: 10.8, y: 7.8))
            leaf.curve(to: NSPoint(x: 3.2, y: 3.4),
                       controlPoint1: NSPoint(x: 6.9, y: 8.2),
                       controlPoint2: NSPoint(x: 3.8, y: 6.2))
            leaf.curve(to: NSPoint(x: 10.8, y: 7.8),
                       controlPoint1: NSPoint(x: 6.9, y: 2.8),
                       controlPoint2: NSPoint(x: 10.1, y: 4.3))
            leaf.close()
            leaf.fill()
            leaf.removeAllPoints()
            leaf.move(to: NSPoint(x: 10.8, y: 7.8))
            leaf.curve(to: NSPoint(x: 17.2, y: 2.4),
                       controlPoint1: NSPoint(x: 10.7, y: 4.3),
                       controlPoint2: NSPoint(x: 13.7, y: 2.1))
            leaf.curve(to: NSPoint(x: 10.8, y: 7.8),
                       controlPoint1: NSPoint(x: 16.9, y: 6.1),
                       controlPoint2: NSPoint(x: 14.2, y: 8.4))
            leaf.close()
            leaf.fill()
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
