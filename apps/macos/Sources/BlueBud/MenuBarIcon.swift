import AppKit

@MainActor
enum MenuBarIcon {
    private static let symbol = NSImage(systemSymbolName: "earbuds", accessibilityDescription: "BlueBud")!
        .withSymbolConfiguration(.init(pointSize: 14, weight: .regular))!
    private static let font = NSFont.monospacedDigitSystemFont(ofSize: 12, weight: .regular)

    /// A single template preserves digit spacing and opacity in the native status item.
    /// Keep the symbol on the right so hiding the percentage doesn't move it.
    static func image(connected: Bool, battery: String?) -> NSImage {
        let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.black]
        let percentage = battery.map { NSAttributedString(string: $0, attributes: attributes) }
        let width = percentage == nil ? 0 : ceil(("100%" as NSString).size(withAttributes: attributes).width) + 4
        let size = NSSize(width: width + symbol.size.width, height: 18)
        let image = NSImage(size: size, flipped: false) { rect in
            let bounds = NSRect(x: width, y: (rect.height - symbol.size.height) / 2,
                                width: symbol.size.width, height: symbol.size.height)
            symbol.draw(in: bounds, from: .zero, operation: .sourceOver, fraction: connected ? 1 : 0.55)
            if let percentage {
                percentage.draw(at: NSPoint(x: width - 4 - ceil(percentage.size().width),
                                             y: (rect.height - percentage.size().height) / 2))
            }
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = battery.map { "BlueBud, \($0)" } ?? "BlueBud"
        return image
    }
}
